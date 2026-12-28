mod support;

use std::io::Cursor;
use std::time::Duration;

use lyracore_package_delta::fixture_ids::{FIXTURE_JERKY, SCENARIO_VENDOR_ENTRY, TEST_WOLF_ENTRY};
use lyracore_test_support::{
    Field, NativeAudience, NativePacket, ReducerConnection, Standalone, WorldSessionObserver,
};
use serde_json::json;
use wow_world_messages::vanilla::{ClientMessage, CMSG_AUTH_SESSION};

#[path = "conformance/auction_offered_item.rs"]
mod auction_offered_item;
#[path = "../../conformance/support/barrens_quest_world.rs"]
mod barrens_quest_world;
#[path = "../../conformance/support/battleground_world.rs"]
mod battleground_world;
#[path = "conformance/buy_in_slot.rs"]
mod buy_in_slot;
#[path = "conformance/buyback.rs"]
mod buyback;
#[path = "conformance/cast_rules.rs"]
mod cast_rules;
#[path = "../../conformance/support/character_world.rs"]
mod character_world;
#[path = "conformance/chat_emotes.rs"]
mod chat_emotes;
#[path = "../../conformance/support/corpse_world.rs"]
mod corpse_world;
#[path = "../../conformance/support/faction_world.rs"]
mod faction_world;
#[path = "../../conformance/support/gameobject_world.rs"]
mod gameobject_world;
#[path = "../../conformance/support/gossip_world.rs"]
mod gossip_world;
#[path = "conformance/group_loot.rs"]
mod group_loot;
#[path = "../../conformance/support/inventory_world.rs"]
mod inventory_world;
#[path = "conformance/item_equip.rs"]
mod item_equip;
#[path = "conformance/item_learn.rs"]
mod item_learn;
#[path = "conformance/item_loot.rs"]
mod item_loot;
#[path = "conformance/loot_refusals.rs"]
mod loot_refusals;
#[path = "conformance/party_broadcasts.rs"]
mod party_broadcasts;
#[path = "conformance/passives.rs"]
mod passives;
#[path = "../../conformance/support/pet_world.rs"]
mod pet_world;
#[path = "../../conformance/support/properties/mod.rs"]
mod properties;
#[path = "conformance/quest_availability.rs"]
mod quest_availability;
#[path = "conformance/quest_reward_spell.rs"]
mod quest_reward_spell;
#[path = "conformance/quest_turn_in.rs"]
mod quest_turn_in;
#[path = "../../conformance/support/quest_world.rs"]
mod quest_world;
#[path = "../../conformance/support/queued_strike_rolls.rs"]
mod queued_strike_spec;
#[path = "conformance/queued_strikes.rs"]
mod queued_strikes;
#[path = "../../conformance/support/ranged_swing_rolls.rs"]
mod ranged_swing_spec;
#[path = "conformance/ranged_swings.rs"]
mod ranged_swings;
#[path = "conformance/repair.rs"]
mod repair;
#[path = "conformance/reputation.rs"]
mod reputation;
#[path = "../../conformance/support/reputation_world.rs"]
mod reputation_world;
#[path = "conformance/restart_departure.rs"]
mod restart_departure;
#[path = "conformance/rolls.rs"]
mod rolls;
#[path = "conformance/skill_unlearning.rs"]
mod skill_unlearning;
#[path = "../../conformance/support/skill_world.rs"]
mod skill_world;
#[path = "conformance/skills.rs"]
mod skills;
#[path = "support/skinning.rs"]
mod skinning;
#[path = "../../conformance/support/social_world.rs"]
mod social_world;
#[path = "../../conformance/support/spell_cast_world.rs"]
mod spell_cast_world;
#[path = "conformance/spell_fields.rs"]
mod spell_fields;
#[path = "../../conformance/support/spell_learning_world.rs"]
mod spell_learning_world;
#[path = "conformance/spell_rolls.rs"]
mod spell_rolls;
#[path = "../../conformance/support/spell_world.rs"]
mod spell_world;
#[path = "conformance/strike_collector.rs"]
mod strike_collector;
#[path = "../../conformance/support/strike_rolls.rs"]
mod strike_rolls;
#[path = "conformance/swing_times.rs"]
mod swing_times;
#[path = "../../conformance/support/talent_world.rs"]
mod talent_world;
#[path = "conformance/taxi.rs"]
mod taxi;
#[path = "../../conformance/support/taxi_chain_route.rs"]
mod taxi_chain_route;
#[path = "../../conformance/support/taxi_route.rs"]
mod taxi_route;
#[path = "conformance/tier1.rs"]
mod tier1;
#[path = "conformance/tracking.rs"]
mod tracking;
#[path = "../../conformance/support/trainer_world.rs"]
mod trainer_world;
#[path = "../../conformance/support/transaction_world.rs"]
mod transaction_world;
#[path = "conformance/transport.rs"]
mod transport;
#[path = "../../conformance/support/weapon_strike_rolls.rs"]
mod weapon_strike_spec;
#[path = "conformance/weapon_strikes.rs"]
mod weapon_strikes;
#[path = "conformance/wire_fields.rs"]
mod wire_fields;
#[path = "../../conformance/support/world_loot_world.rs"]
mod world_loot_world;

#[path = "conformance/who_search.rs"]
mod who_search;

fn fixture(name: &str) -> (Standalone, u64, String) {
    fixture_in(Standalone::start(name))
}

fn fixture_in(mut shard: Standalone) -> (Standalone, u64, String) {
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    let credentials = serde_json::to_string(&vec![0u8; 32]).unwrap();
    shard.assert_call(
        "provision_account",
        &["\"CONFORMANCE\"", &credentials, &credentials],
    );
    let account = shard.query_rows("SELECT id FROM game_account WHERE username = 'CONFORMANCE'")[0]
        ["id"]
        .clone();
    shard.assert_call(
        "create_character",
        &[
            &account,
            "\"Conformance\"",
            "1",
            "1",
            "0",
            "0",
            "0",
            "0",
            "0",
            "0",
        ],
    );
    let guid: u64 = shard.query_rows("SELECT guid FROM game_character WHERE name = 'Conformance'")
        [0]["guid"]
        .parse()
        .unwrap();

    (shard, guid, account)
}

fn enter(shard: &Standalone, guid: u64) -> ReducerConnection {
    let mut connection = shard.connect_reducers(&["SELECT * FROM game_native_packet"]);
    connection.call("native_world_open", json!([42])).unwrap();
    connection
        .call("debug_native_enter_world", json!([guid]))
        .unwrap();
    connection
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_reserved_name_refuses_entry_and_stays_locked_after_removal() {
    let (shard, guid, _) = fixture("native-name-policy");
    shard.assert_call("native_set_reserved_names", &[r#"["cONFormaNce"]"#, "true"]);
    for reserved in [true, false] {
        if !reserved {
            shard.assert_call(
                "native_set_reserved_names",
                &[r#"["conformance"]"#, "false"],
            );
        }
        let mut connection = shard.connect_reducers(&["SELECT * FROM game_native_packet"]);
        connection.call("native_world_open", json!([42])).unwrap();
        let result = connection
            .call("debug_native_enter_world", json!([guid]))
            .unwrap();
        assert_eq!(count_opcode(result.packets(), 0x0041), 1);
        let rows = shard.query_rows(&format!(
            "SELECT rename_required, online FROM game_character WHERE guid = {guid}"
        ));
        assert_eq!(rows[0]["rename_required"], "true");
        assert_eq!(rows[0]["online"], "false");
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn rename_requires_an_owned_flagged_character_and_swaps_the_folded_name() {
    let (shard, guid, account) = fixture("native-rename");
    let mut connection = enter(&shard, guid);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET player_flags = 32 WHERE guid = {guid}"
    ));
    let logout = connection
        .call("native_world_receive", json!([0x004bu32, []]))
        .unwrap();
    assert_eq!(count_opcode(logout.packets(), 0x004d), 1);

    let create = |name: &str| {
        shard.assert_call(
            "create_character",
            &[
                &account,
                &serde_json::to_string(name).unwrap(),
                "1",
                "1",
                "0",
                "0",
                "0",
                "0",
                "0",
                "0",
            ],
        )
    };
    create("mIxEd");
    // Simulate the first availability check after an additive upgrade.
    shard.assert_sql("DELETE FROM game_local_character_name");
    shard.assert_sql("UPDATE game_character SET rename_required = true WHERE guid = 1");
    shard.assert_call("native_set_reserved_names", &[r#"["keeper"]"#, "true"]);
    let mut rename = |target: u64, name: &str| {
        let mut body = target.to_le_bytes().to_vec();
        body.extend_from_slice(name.as_bytes());
        body.push(0);
        let result = connection
            .call("native_world_receive", json!([0x02c7u32, body]))
            .unwrap();
        let packets = result.packets();
        assert_eq!(packets.len(), 1);
        assert_eq!(packets[0].opcode, Some(0x02c8));
        packets[0].body.clone()
    };
    assert_eq!(rename(1, "kEEper"), [0x4b]);
    assert_eq!(rename(1, "Clara"), [0x2f]);
    assert_eq!(rename(guid, "Clara"), [0x2f]);
    shard.assert_sql(&format!(
        "UPDATE game_character SET rename_required = true WHERE guid = {guid}"
    ));
    assert_eq!(rename(guid, "cONFORMANCE"), [0x2f]);
    assert_eq!(rename(guid, "Mixed"), [0x2f]);
    let mut success = vec![0];
    success.extend(guid.to_le_bytes());
    success.extend_from_slice(b"Clara\0");
    assert_eq!(rename(guid, "cLARA"), success);
    assert_eq!(rename(guid, "Another"), [0x2f]);
    let rows = shard.query_rows(&format!(
        "SELECT name, rename_required, account_id FROM game_character WHERE guid = {guid}"
    ));
    assert_eq!(rows[0]["name"], "Clara");
    assert_eq!(rows[0]["account_id"], account);
    assert_eq!(rows[0]["rename_required"], "false");
    create("Conformance");
    let names = shard.query_rows(&format!(
        "SELECT folded FROM game_local_character_name WHERE character_guid = {guid}"
    ));
    assert_eq!(names.len(), 1);
    assert_eq!(names[0]["folded"], "clara");
    let deletion = connection
        .call(
            "native_world_receive",
            json!([0x0038u32, guid.to_le_bytes()]),
        )
        .unwrap();
    assert_eq!(count_opcode(deletion.packets(), 0x003c), 1);
    create("cLARA");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn deletion_reports_a_guild_leader_refusal_only_to_its_account() {
    let (shard, guid, account) = fixture("native-delete-owner");
    let actor = lyracore_test_support::actor(1);
    let guild = |leader_guid: u64, leader_name: &str, leader_account: u64, name: &str| {
        json!({
            "gmCreate": {
                "leader_guid": leader_guid,
                "leader_name": leader_name,
                "leader_team": 469,
                "leader_realm_account": leader_account,
                "gm_level": 3,
                "name": name,
            }
        })
        .to_string()
    };
    shard.assert_call(
        "realm_guild_op",
        &[&actor, &guild(1, "Tester", 1, "Foreign Guild")],
    );
    shard.assert_call(
        "realm_guild_op",
        &[
            &actor,
            &guild(guid, "Conformance", account.parse().unwrap(), "Own Guild"),
        ],
    );
    let mut connection = enter(&shard, guid);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET player_flags = 32 WHERE guid = {guid}"
    ));
    let logout = connection
        .call("native_world_receive", json!([0x004bu32, []]))
        .unwrap();
    assert_eq!(count_opcode(logout.packets(), 0x004d), 1);

    let mut delete = |target: u64| {
        buy_in_slot::request(&mut connection, 0x0038, target.to_le_bytes().to_vec())
            .into_iter()
            .filter_map(|(opcode, body)| (opcode == 0x003c).then_some(body))
            .collect::<Vec<_>>()
    };
    assert!(delete(0).is_empty());
    assert!(delete(1).is_empty());
    assert_eq!(delete(guid), [vec![0x3a]]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn revoking_gm_clears_live_and_pending_privileges_for_the_account() {
    use lyracore_shared::constants::player_flags::GM;

    let (shard, guid, account) = fixture("native-gm-revocation");
    shard.assert_call(
        "create_character",
        &[&account, "\"Alt\"", "1", "1", "0", "0", "0", "0", "0", "0"],
    );
    shard.assert_sql(
        "UPDATE game_character SET gm_level = 2, pending_godmode = true, pending_run_speed_mult_bp = 30000 \
         WHERE name = 'Alt'",
    );
    shard.assert_call("set_gm_level", &["\"Conformance\"", "3"]);
    let mut connection = enter(&shard, guid);
    for command in [
        ".gm on",
        ".god on",
        ".gm visible off",
        ".speed 3",
        ".whispers on",
    ] {
        let mut body = 0u32.to_le_bytes().to_vec();
        body.extend(7u32.to_le_bytes());
        body.extend(command.as_bytes());
        body.push(0);
        connection
            .call("native_world_receive", json!([0x0095u32, body]))
            .unwrap();
    }

    let live = || {
        shard.query_rows(&format!(
            "SELECT godmode, gm_invisible, player_flags, run_speed_mult_bp \
             FROM game_world_entity WHERE guid = {guid}"
        ))
    };
    let before = live();
    assert_eq!(before[0]["godmode"], "true");
    assert_eq!(before[0]["gm_invisible"], "true");
    assert_eq!(before[0]["run_speed_mult_bp"], "30000");
    assert_ne!(before[0]["player_flags"].parse::<u32>().unwrap() & GM, 0);
    assert_eq!(
        shard
            .query_rows("SELECT * FROM game_staff_accept_whispers")
            .len(),
        1
    );

    shard.assert_call("set_gm_level", &["\"Conformance\"", "0"]);

    let after = live();
    assert_eq!(after[0]["godmode"], "false");
    assert_eq!(after[0]["gm_invisible"], "false");
    assert_eq!(after[0]["run_speed_mult_bp"], "30000");
    assert_eq!(after[0]["player_flags"].parse::<u32>().unwrap() & GM, 0);
    assert!(shard
        .query_rows("SELECT * FROM game_staff_accept_whispers")
        .is_empty());
    let alt = shard.query_rows(
        "SELECT gm_level, pending_godmode, pending_run_speed_mult_bp FROM game_character WHERE name = 'Alt'",
    );
    assert_eq!(alt[0]["gm_level"], "0");
    assert_eq!(alt[0]["pending_godmode"], "false");
    assert_eq!(alt[0]["pending_run_speed_mult_bp"], "30000");
}

fn login_near_pack(name: &str, played: u32) -> (Standalone, u64) {
    let (shard, character, _) = fixture(name);
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    shard.assert_sql("DELETE FROM game_faction_template WHERE id = 1 OR id = 14");
    shard.insert_rows(
        "game_faction_template",
        &[
            &[
                ("id", &1),
                ("faction", &1),
                ("faction_group", &3),
                ("friend_group", &2),
                ("enemy_group", &12),
            ],
            &[
                ("id", &14),
                ("faction", &14),
                ("faction_group", &8),
                ("enemy_group", &1),
                ("flags", &1),
            ],
        ],
    );
    // Creature::CanBeTargetedByCallForHelp checks Unit::IsTargetableBy,
    // which excludes a player watching the first-login cinematic.
    shard.assert_sql(&format!(
        "UPDATE game_character SET played_total_secs = {played}, x = 0, y = 0, z = 0, orientation = 0, level = 1 WHERE guid = {character}"
    ));
    shard.assert_call("debug_spawn_player_entity", &[&character.to_string()]);
    for distance in [15, 23] {
        shard.assert_call(
            "debug_spawn_at_feet",
            &[
                &character.to_string(),
                &TEST_WOLF_ENTRY.to_string(),
                &distance.to_string(),
            ],
        );
    }
    assert!(shard
        .query_rows("SELECT * FROM game_melee_attack")
        .is_empty());

    (shard, character)
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_first_login_cinematic_prevents_aggro_until_it_ends() {
    let (shard, character) = login_near_pack("native-login-cinematic-aggro", 0);
    let mut connection = enter(&shard, character);
    let attacks = || {
        shard.query_rows(&format!(
            "SELECT attacker_guid FROM game_melee_attack WHERE target_guid = {character}"
        ))
    };
    assert!(attacks().is_empty(), "AddToWorld during the cinematic");
    shard.assert_call("debug_advance_roll_batch", &["20"]);
    assert!(
        attacks().is_empty(),
        "the next proximity check during the cinematic"
    );
    connection
        .call("native_world_receive", json!([0xfcu32, []]))
        .unwrap();
    shard.assert_call("debug_advance_roll_batch", &["20"]);
    assert_eq!(
        attacks().len(),
        1,
        "the nearby wolf notices the viewer after the cinematic"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn native_login_calls_nearby_pack_assistance() {
    use lyracore_shared::constants::unit_flags;

    let (shard, character) = login_near_pack("native-login-assistance", 1);
    let creatures = shard.query_rows(&format!(
        "SELECT guid FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY} AND (x = 15 OR x = 23)"
    ));
    assert_eq!(creatures.len(), 2);
    let engaged = || {
        let mut engaged = shard
            .query_rows(&format!(
                "SELECT attacker_guid FROM game_melee_attack WHERE target_guid = {character}"
            ))
            .into_iter()
            .map(|row| row["attacker_guid"].parse::<u64>().unwrap())
            .collect::<Vec<_>>();
        engaged.sort_unstable();
        engaged
    };
    let near = shard.query_rows(&format!(
        "SELECT guid FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY} AND x = 15"
    ))[0]["guid"]
        .parse::<u64>()
        .unwrap();
    let _connection = enter(&shard, character);
    assert_eq!(
        engaged(),
        [near],
        "the nearer wolf notices the Character on login"
    );
    shard.assert_call("debug_advance_roll_batch", &["30"]);
    let mut expected = creatures
        .iter()
        .map(|row| row["guid"].parse::<u64>().unwrap())
        .collect::<Vec<_>>();
    expected.sort_unstable();
    assert_eq!(
        engaged(),
        expected,
        "its pack mate answers the call for assistance 1.5 seconds later"
    );
    for guid in expected.into_iter().chain([character]) {
        let flags = shard.query_rows(&format!(
            "SELECT unit_flags FROM game_world_entity WHERE guid = {guid}"
        ))[0]["unit_flags"]
            .parse::<u32>()
            .unwrap();
        assert_ne!(flags & unit_flags::IN_COMBAT, 0, "{guid} must be in combat");
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn vendor_purchases_acknowledge_the_offer_before_the_npc_receipt() {
    let (shard, guid, _) = fixture("vendor-purchase-replies");
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET buy_count = 5 WHERE entry = {FIXTURE_JERKY}"
    ));
    shard.assert_call("debug_spawn_player_entity", &[&guid.to_string()]);
    shard.assert_call(
        "debug_spawn_at_feet",
        &[&guid.to_string(), &SCENARIO_VENDOR_ENTRY.to_string(), "2.0"],
    );
    let vendor: u64 = shard
        .query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE entry = {SCENARIO_VENDOR_ENTRY}"
        ))
        .iter()
        .map(|row| row["guid"].parse::<u64>().unwrap())
        .max()
        .unwrap();
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET money = 50000 WHERE guid = {guid}"
    ));
    let mut connection = enter(&shard, guid);
    connection.drain_packets();
    for (count, expected_slot) in [(2u8, None), (1, Some(u32::MAX)), (0, Some(u32::MAX))] {
        let mut body = vendor.to_le_bytes().to_vec();
        body.extend(FIXTURE_JERKY.to_le_bytes());
        body.extend([count, 1]);
        connection
            .call("native_world_receive", json!([0x1a2u32, body]))
            .unwrap();
        let packets: Vec<_> = connection
            .drain_packets()
            .into_iter()
            .filter_map(|packet| {
                let opcode = packet.opcode?;
                matches!(opcode, 0x1a4 | 0x166).then_some((opcode, packet.body))
            })
            .collect();
        assert_eq!(
            packets.iter().map(|p| p.0).collect::<Vec<_>>(),
            [0x1a4, 0x166]
        );
        let mut acknowledgement = vendor.to_le_bytes().to_vec();
        acknowledgement.extend(2u32.to_le_bytes());
        acknowledgement.extend(u32::MAX.to_le_bytes());
        acknowledgement.extend(u32::from(count.max(1)).to_le_bytes());
        assert_eq!(packets[0].1, acknowledgement);
        let receipt = &packets[1].1;
        assert_eq!(u32::from_le_bytes(receipt[8..12].try_into().unwrap()), 1);
        assert_eq!(
            u32::from_le_bytes(receipt[25..29].try_into().unwrap()),
            FIXTURE_JERKY
        );
        assert_eq!(
            u32::from_le_bytes(receipt[37..41].try_into().unwrap()),
            u32::from(count.max(1)) * 5
        );
        if let Some(slot) = expected_slot {
            assert_eq!(
                u32::from_le_bytes(receipt[21..25].try_into().unwrap()),
                slot
            );
        }
    }
}

fn fields(packets: Vec<NativePacket>, guid: u64) -> std::collections::BTreeMap<u16, u32> {
    let mut fields = std::collections::BTreeMap::new();
    for packet in packets {
        let Some(opcode) = packet.opcode else {
            continue;
        };
        for update in properties::updates(opcode, &packet.body).unwrap() {
            if update.guid == guid {
                fields.extend(update.fields);
            }
        }
    }
    fields
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn quest_slots_survive_reconnect_and_reuse_only_the_abandoned_slot() {
    let (shard, guid, _) = fixture("quest-slot-reconnect");
    // Disconnect must put the Character offline before we advance the virtual clock.
    shard.assert_call(
        "native_set_world_settings",
        &[r#""Welcome to LyraCore.""#, "false", "1", "false"],
    );
    for statement in quest_world::STATEMENTS {
        shard.assert_sql(statement);
    }
    shard.assert_call("debug_spawn_player_entity", &[&guid.to_string()]);
    for quest in [15, 7] {
        shard.assert_call(
            "debug_grant_quest",
            &[&guid.to_string(), &quest.to_string()],
        );
    }
    let mut first = enter(&shard, guid);
    first.drain_packets();
    first
        .call("native_world_receive", json!([0x193u32, [0u8, 19]]))
        .unwrap();
    let swapped = fields(first.drain_packets(), guid);
    assert_eq!(swapped.get(&198), Some(&0));
    assert_eq!(swapped.get(&255), Some(&15));
    drop(first);
    assert!(lyracore_test_support::poll_until(
        Duration::from_secs(5),
        || {
            shard
                .query_rows(&format!(
                    "SELECT guid FROM game_world_entity WHERE guid = {guid}"
                ))
                .is_empty()
        }
    ));
    let mut second = enter(&shard, guid);
    let restored = fields(second.drain_packets(), guid);
    assert_eq!(restored.get(&201), Some(&7));
    assert_eq!(restored.get(&255), Some(&15));
    second
        .call("native_world_receive", json!([0x194u32, [19u8]]))
        .unwrap();
    assert_eq!(fields(second.drain_packets(), guid).get(&255), Some(&0));
    shard.assert_call("debug_grant_quest", &[&guid.to_string(), "433"]);
    second
        .call("native_world_receive", json!([0x1dcu32, vec![0u8; 8]]))
        .unwrap();
    let accepted = fields(second.drain_packets(), guid);
    assert_eq!(accepted.get(&198), Some(&433));
    assert!(!accepted.contains_key(&201));
    drop(second);
    assert!(lyracore_test_support::poll_until(
        Duration::from_secs(5),
        || {
            shard
                .query_rows(&format!(
                    "SELECT guid FROM game_world_entity WHERE guid = {guid}"
                ))
                .is_empty()
        }
    ));
    shard.assert_sql("DELETE FROM game_character_quest_log");
    let mut legacy = enter(&shard, guid);
    let projected = fields(legacy.drain_packets(), guid);
    assert_eq!(projected.get(&198), Some(&7));
    assert_eq!(projected.get(&201), Some(&433));
    legacy
        .call("native_world_receive", json!([0x194u32, [0u8]]))
        .unwrap();
    assert_eq!(fields(legacy.drain_packets(), guid).get(&198), Some(&0));
    let rows = shard.query_rows(&format!(
        "SELECT entries FROM game_character_quest_log WHERE character_guid = {guid}"
    ));
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["entries"], "0433000000000000000000");
}

fn packet(packet: &NativePacket, connection_id: u128, opcode: u16) -> wire_client::decode::Packet {
    assert_ne!(packet.id, 0);
    assert_eq!(packet.audience, NativeAudience::Connection(connection_id));
    assert_eq!(packet.opcode, Some(opcode));
    assert!(!packet.close_after);
    assert_eq!(packet.not_before_micros, 0);
    assert!(!packet.authentication_complete);
    wire_client::decode::decode(opcode, &packet.body).unwrap()
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn operator_connection_enters_world_and_receives_pong() {
    let (shard, guid, _) = fixture_in(Standalone::start_for_strangers("native-conformance"));
    let accounts = shard.query_rows("SELECT * FROM game_account");
    let mut anonymous = shard.connect_reducers_anonymous(&[]);
    let refused = anonymous
        .call("debug_native_enter_world", json!([guid]))
        .unwrap_err();
    assert!(refused.contains("operator"), "{refused}");
    let mut connection = enter(&shard, guid);
    assert_eq!(shard.query_rows("SELECT * FROM game_account"), accounts);
    assert!(shard.query_rows("SELECT * FROM game_session").is_empty());
    assert!(shard
        .query_rows("SELECT * FROM game_native_cipher")
        .is_empty());
    assert_eq!(
        shard.query_rows("SELECT * FROM game_native_player").len(),
        1
    );
    assert_eq!(
        shard
            .query_rows(&format!(
                "SELECT * FROM game_world_entity WHERE guid = {guid}"
            ))
            .len(),
        1
    );
    let sequence = 0x12345678u32;
    let body: Vec<u8> = sequence
        .to_le_bytes()
        .into_iter()
        .chain(25u32.to_le_bytes())
        .collect();
    let result = connection
        .call("native_world_receive", json!([0x1dcu32, body]))
        .unwrap();
    let rows = result.packets();
    assert_eq!(rows.len(), 1, "{rows:?}");
    let pong = packet(&rows[0], connection.connection_id(), 0x1dd);
    assert_eq!(
        pong.fields["sequence"],
        wire_client::decode::Field::Unsigned(sequence.into())
    );
    assert!(shard
        .query_rows("SELECT * FROM game_native_packet")
        .is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn guild_note_errors_use_the_normalized_target_and_ignore_empty_names() {
    let (shard, guid, _) = fixture("guild-note-names");
    let create = json!({"gmCreate": {
        "leader_guid": guid, "leader_name": "Conformance", "leader_team": 469,
        "leader_realm_account": guid, "gm_level": 1, "name": "Note Guild"
    }});
    shard.assert_call(
        "realm_guild_op",
        &[&lyracore_test_support::actor(guid), &create.to_string()],
    );
    let mut connection = enter(&shard, guid);
    for opcode in [0x234, 0x235] {
        let mut edit = |name: &str| {
            let body = format!("{name}\0Note\0").into_bytes();
            buy_in_slot::request(&mut connection, opcode, body)
        };
        assert!(!edit("").iter().any(|(op, _)| *op == 0x93));
        let packets = edit("aBSent");
        let (_, body) = packets.iter().find(|(op, _)| *op == 0x93).unwrap();
        assert_eq!(&body[4..11], b"Absent\0");
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn bind_sight_can_return_to_the_body_and_resume_the_same_unit() {
    let (shard, mut connection, guid, npc) = buy_in_slot::stage("camera-bound");
    check_camera_switch(&shard, &mut connection, guid, npc);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_ground_far_sight_guid_resolves_as_a_dynamic_object() {
    use lyracore_shared::guid::{compose, DYNAMIC_OBJECT};
    let (shard, mut connection, guid, _) = buy_in_slot::stage("camera-ground");
    let focus = compose(DYNAMIC_OBJECT, 71);
    let body = &shard.query_rows(&format!(
        "SELECT map_id, instance_id FROM game_world_entity WHERE guid = {guid}"
    ))[0];
    let map = body["map_id"].parse::<u32>().unwrap();
    let instance = body["instance_id"].parse::<u64>().unwrap();
    shard.insert_row(
        "game_dynamic_object",
        &[
            ("guid", &focus),
            ("caster_guid", &guid),
            ("map_id", &map),
            ("instance_id", &instance),
            ("spell_id", &6196u32),
            ("cell", &lyracore_shared::spatial::cell_id_at(0., 0.)),
        ],
    );
    check_camera_switch(&shard, &mut connection, guid, focus);
}

fn check_camera_switch(
    shard: &Standalone,
    connection: &mut ReducerConnection,
    guid: u64,
    focus: u64,
) {
    shard.assert_sql(&format!(
        "UPDATE game_aoi_viewer SET focus = {focus}, remote = true WHERE guid = {guid}"
    ));
    for operation in [0u8, 1] {
        buy_in_slot::request(connection, 0x27a, vec![operation]);
        let row = &shard.query_rows(&format!(
            "SELECT focus, remote, cell FROM game_aoi_viewer WHERE guid = {guid}"
        ))[0];
        assert_eq!(row["focus"], focus.to_string());
        assert_eq!(row["remote"], (operation == 1).to_string());
        let (table, target) = if operation == 0 {
            ("game_world_entity", guid)
        } else if lyracore_shared::guid::high(focus) == lyracore_shared::guid::DYNAMIC_OBJECT {
            ("game_dynamic_object", focus)
        } else {
            ("game_world_entity", focus)
        };
        let expected =
            &shard.query_rows(&format!("SELECT cell FROM {table} WHERE guid = {target}"))[0];
        assert_eq!(row["cell"], expected["cell"]);
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn guild_windows_require_a_nearby_vendor_out_of_combat() {
    use buy_in_slot::{request, stage};
    use lyracore_shared::constants::{npc_flags, unit_flags};

    let (shard, mut connection, guid, npc) = stage("guild-window-reach");
    let flags = npc_flags::PETITIONER | npc_flags::TABARDDESIGNER;
    let x = shard.query_rows(&format!(
        "SELECT x FROM game_world_entity WHERE guid = {guid}"
    ))[0]["x"]
        .parse::<f32>()
        .unwrap();
    for (distance, state, visible) in [
        (9.0, 0, false),
        (1.0, unit_flags::IN_COMBAT, false),
        (1.0, 0, true),
    ] {
        shard.assert_sql(&format!("UPDATE game_world_entity SET npc_flags = {flags}, unit_flags = {state}, x = {} WHERE guid = {npc}", x + distance));
        for (opcode, reply) in [(0x1bb, 0x1bc), (0x1f2, 0x1f2)] {
            let packets = request(&mut connection, opcode, npc.to_le_bytes().to_vec());
            assert_eq!(packets.iter().any(|(op, _)| *op == reply), visible);
        }
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn only_buying_a_charter_needs_a_petitioner_who_also_designs_tabards() {
    use buy_in_slot::{money, request, stage};
    use lyracore_shared::constants::npc_flags::{PETITIONER, TABARDDESIGNER};

    let (shard, mut connection, guid, npc) = stage("charter-list-flags");
    let list = npc.to_le_bytes().to_vec();
    let mut buy = list.clone();
    buy.extend([0; 12]);
    buy.extend(b"Night Watch\0");
    buy.extend([0; 51]);
    let flags = |value: u32| {
        shard.assert_sql(&format!(
            "UPDATE game_world_entity SET npc_flags = {value} WHERE guid = {npc}"
        ));
    };
    flags(TABARDDESIGNER);
    assert!(!request(&mut connection, 0x1bb, list.clone())
        .iter()
        .any(|(op, _)| *op == 0x1bc));
    flags(PETITIONER);
    request(&mut connection, 0x1bd, buy);
    assert_eq!(money(&shard, guid), "50000");
    assert!(request(&mut connection, 0x1bb, list.clone())
        .iter()
        .any(|(op, body)| *op == 0x1bc && body.starts_with(&list)));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn feign_death_blocks_guild_purchases_before_debit() {
    use buy_in_slot::{feign_death, money, request, stage};
    use lyracore_shared::constants::npc_flags::{PETITIONER, TABARDDESIGNER};

    for (name, opcode) in [("charter-feign", 0x1bd), ("emblem-feign", 0x1f1)] {
        let (shard, mut connection, guid, npc) = stage(name);
        let held = feign_death(&shard, guid);
        assert!(held());
        shard.assert_sql(&format!(
            "UPDATE game_world_entity SET npc_flags = {} WHERE guid = {npc}",
            PETITIONER | TABARDDESIGNER
        ));
        let mut body = npc.to_le_bytes().to_vec();
        if opcode == 0x1bd {
            body.extend([0; 12]);
            body.extend(b"Night Watch\0");
            body.extend([0; 51]);
            shard.assert_call("debug_set_money", &[&guid.to_string(), "0"]);
        } else {
            body.extend([0; 20]);
        }
        let before = money(&shard, guid);
        let packets = request(&mut connection, opcode, body);
        assert!(held());
        assert_eq!(money(&shard, guid), before);
        assert!(!packets.iter().any(|(op, _)| *op == 0x1a5));
        assert!(!packets.contains(&(0x1f1, 0u32.to_le_bytes().to_vec())));
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn guild_queries_at_selection_return_the_unbought_emblem_or_a_command_error() {
    let (shard, guid, _) = fixture("native-guild-query");
    let create = json!({"gmCreate": {
        "leader_guid": guid, "leader_name": "Conformance", "leader_team": 469,
        "leader_realm_account": guid, "gm_level": 1, "name": "Tracer Guild"
    }});
    shard.assert_call(
        "realm_guild_op",
        &[&lyracore_test_support::actor(guid), &create.to_string()],
    );
    let id: u32 = shard.query_rows("SELECT guild_id FROM game_guild")[0]["guild_id"]
        .parse()
        .unwrap();
    let mut connection = enter(&shard, guid);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET player_flags = 32 WHERE guid = {guid}"
    ));
    let logout = connection
        .call("native_world_receive", json!([0x004bu32, []]))
        .unwrap();
    assert_eq!(count_opcode(logout.packets(), 0x004d), 1);
    let mut query = |guild_id: u32| {
        let result = connection
            .call(
                "native_world_receive",
                json!([0x0054u32, guild_id.to_le_bytes()]),
            )
            .unwrap();
        let packets = result.packets();
        assert_eq!(packets.len(), 1);
        packets[0].clone()
    };
    let known = query(id);
    assert_eq!(known.opcode, Some(0x0055));
    assert_eq!(known.body[..4], id.to_le_bytes());
    assert!(known.body.ends_with(&[0xff; 20]));
    let missing = query(id + 1);
    assert_eq!(missing.opcode, Some(0x0093));
    assert_eq!(missing.body, [0, 0, 0, 0, 0, 9, 0, 0, 0]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn query_time_stops_at_character_selection() {
    let (shard, guid, _) = fixture("native-query-time");
    let mut connection = enter(&shard, guid);
    let mut request = |opcode: u32| {
        connection
            .call("native_world_receive", json!([opcode, []]))
            .unwrap()
    };
    assert_eq!(count_opcode(request(0x01ce).packets(), 0x01cf), 1);
    // Resting allows immediate logout to Character selection.
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET player_flags = 32 WHERE guid = {guid}"
    ));
    assert_eq!(count_opcode(request(0x004b).packets(), 0x004d), 1);
    assert_eq!(count_opcode(request(0x01ce).packets(), 0x01cf), 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn missing_template_queries_reply_with_only_the_flagged_entry() {
    let (shard, guid, _) = fixture("native-missing-templates");
    let mut connection = enter(&shard, guid);
    let mut body = 999_999u32.to_le_bytes().to_vec();
    body.extend(0u64.to_le_bytes());
    for (request, response) in [(0x0060u32, 0x0061), (0x005E, 0x005F), (0x0056, 0x0058)] {
        let result = connection
            .call("native_world_receive", json!([request, body]))
            .unwrap();
        let replies = result.packets();
        assert_eq!(replies.len(), 1, "request {request:#06x}: {replies:?}");
        let reply = &replies[0];
        assert_eq!(
            reply.audience,
            NativeAudience::Connection(connection.connection_id())
        );
        assert_eq!(reply.opcode, Some(response));
        assert_eq!(reply.body, 0x800F_423Fu32.to_le_bytes());
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_missing_near_teleport_ack_holds_only_movement_until_it_expires() {
    const HEARTBEAT: u32 = 0xee;
    let (shard, guid, _) = fixture("native-teleport-expiry");
    let mut connection = enter(&shard, guid);
    connection.drain_packets();
    shard.assert_call(
        "debug_teleport",
        &[&guid.to_string(), "0", "20", "0", "0", "0"],
    );
    connection.drain_packets();

    let x = || {
        shard.query_rows(&format!(
            "SELECT x FROM game_world_entity WHERE guid = {guid}"
        ))[0]["x"]
            .parse::<f32>()
            .unwrap()
    };
    let query = |connection: &mut ReducerConnection| {
        connection
            .call("native_world_receive", json!([0x1ceu32, Vec::<u8>::new()]))
            .unwrap()
    };
    let step = |connection: &mut ReducerConnection, time: u32| {
        let mut movement = 0u32.to_le_bytes().to_vec();
        movement.extend(time.to_le_bytes());
        // A heartbeat within PERSIST_MAX_DRIFT_YD of the stored position is not stored.
        for value in [25f32, 0.0, 0.0, 0.0] {
            movement.extend(value.to_le_bytes());
        }
        movement.extend(0u32.to_le_bytes());
        connection
            .call("native_world_receive", json!([HEARTBEAT, movement]))
            .unwrap();
    };
    let answered = |packets: &[NativePacket]| packets.iter().any(|p| p.opcode == Some(463));

    assert!(answered(query(&mut connection).packets()));
    step(&mut connection, 1000);
    assert_eq!(x(), 20.0, "movement waits for the acknowledgement");

    std::thread::sleep(Duration::from_secs(21));
    let response = query(&mut connection);
    assert!(answered(response.packets()));
    let has_heartbeat = |packet: &NativePacket| packet.opcode == Some(HEARTBEAT as u16);
    assert!(
        response.packets().iter().any(has_heartbeat)
            || connection.drain_packets().iter().any(has_heartbeat)
    );
    assert_eq!(
        shard.query_rows("SELECT teleport FROM game_native_player")[0]["teleport"],
        "(none = ())"
    );
    step(&mut connection, 2000);
    assert_eq!(x(), 25.0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn fixture_entry_preserves_login_credentials_and_refuses_the_old_fixture_key() {
    let (shard, guid, account) = fixture("native-conformance-session");
    let key = serde_json::to_string(&vec![0x37u8; 40]).unwrap();
    shard.assert_call(
        "establish_session",
        &[&account, &key, r#"{"__identity__":"0x1234"}"#],
    );
    let sessions = shard.query_rows("SELECT * FROM game_session");
    let accounts = shard.query_rows("SELECT * FROM game_account");
    let connection = enter(&shard, guid);
    assert_eq!(shard.query_rows("SELECT * FROM game_session"), sessions);
    assert_eq!(shard.query_rows("SELECT * FROM game_account"), accounts);
    assert!(shard
        .query_rows("SELECT * FROM game_native_cipher")
        .is_empty());

    let mut wire = shard.connect_reducers(&["SELECT * FROM game_native_packet"]);
    wire.call("native_world_open", json!([42])).unwrap();
    let mut frame = Vec::new();
    CMSG_AUTH_SESSION {
        build: 5875,
        server_id: 0,
        username: "CONFORMANCE".into(),
        client_seed: 0,
        // SHA-1 for CONFORMANCE, client seed 0, server seed 42 and key [0x5a; 40].
        client_proof: [
            0, 219, 190, 39, 108, 63, 12, 6, 223, 186, 9, 97, 43, 173, 114, 133, 133, 42, 164, 178,
        ],
        addon_info: vec![],
    }
    .write_unencrypted_client(&mut Cursor::new(&mut frame))
    .unwrap();
    let rows = wire
        .call("native_world_receive", json!([0x1edu32, &frame[6..]]))
        .unwrap();
    let response = &rows.packets()[0];
    assert_eq!(response.opcode, Some(494));
    // SMSG_AUTH_RESPONSE carries AUTH_FAILED as the single result byte 13.
    assert_eq!(response.body, [13]);
    assert!(response.close_after);
    drop(connection);
    assert!(lyracore_test_support::poll_until(
        Duration::from_secs(5),
        || {
            shard
                .query_rows("SELECT * FROM game_native_conformance_connection")
                .is_empty()
        }
    ));
    assert_eq!(shard.query_rows("SELECT * FROM game_session"), sessions);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_later_transaction_delivers_packets_without_another_client_request() {
    use lyracore_protocol::codec::build_values_update_raw;
    use lyracore_protocol::codec::update_mask::{idx, UpdateMaskValues};
    let (shard, guid, _) = fixture("native-conformance-later");
    let mut connection = enter(&shard, guid);
    assert!(!connection.drain_packets().is_empty());
    shard.assert_call("debug_set_money", &[&guid.to_string(), "12345"]);
    let mut money = UpdateMaskValues::new();
    money.set_u32(idx::PLAYER_FIELD_COINAGE, 12345);
    let (_, expected) = build_values_update_raw(guid, &money);
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let mut rows = Vec::new();
    while std::time::Instant::now() < deadline {
        rows.extend(connection.wait_for_packets(Duration::from_secs(1)).unwrap());
        if rows.iter().any(|packet| {
            matches!(packet.audience, NativeAudience::Connection(_))
                && packet.opcode == Some(169)
                && packet.body == expected
        }) {
            return;
        }
    }
    panic!("expected coinage values from the later transaction: {rows:?}");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn character_health_reaches_strangers_as_a_percent_and_the_party_in_full() {
    use lyracore_shared::spell::taxonomy::{A_MOD_STAT, STAT_STA, T_SELF};
    const STAMINA_BUFF: u32 = 5_090_410;

    let (shard, subject, _) = fixture("native-health-visibility");
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    shard.assert_sql(&format!(
        "UPDATE game_character SET x = 0, y = 0, z = 0 WHERE guid = {subject}"
    ));
    let viewer = add_observer(&shard, 5, 0);
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &STAMINA_BUFF),
            ("name", &"Stamina fixture"),
            ("school_mask", &1),
            ("duration_ms", &600_000),
            ("spell_level", &1),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &(STAMINA_BUFF * 4)),
            ("spell_id", &STAMINA_BUFF),
            ("kind", &A_MOD_STAT),
            ("base_points", &10),
            ("target", &T_SELF),
            ("p_0", &STAT_STA),
            ("p_0_kind", &1),
        ],
    );
    let mut own = enter(&shard, subject);
    let other = enter(&shard, viewer);
    let (own_id, other_id) = (own.connection_id(), other.connection_id());
    let units = [subject, viewer];
    let solo = |unit: u64, connection: u128| {
        let (health, max_health) = vitals(&shard, unit);
        vec![
            (
                unit,
                HealthDelivery::aoi_except(connection),
                hidden(health, max_health),
            ),
            (
                unit,
                HealthDelivery::Connection(connection),
                (Some(health), Some(max_health)),
            ),
        ]
    };
    let party = |unit: u64| {
        let (health, max_health) = vitals(&shard, unit);
        vec![
            (
                unit,
                HealthDelivery::aoi_except(if unit == subject { own_id } else { other_id }),
                hidden(health, max_health),
            ),
            (
                unit,
                HealthDelivery::Connection(own_id),
                (Some(health), Some(max_health)),
            ),
            (
                unit,
                HealthDelivery::Connection(other_id),
                (Some(health), Some(max_health)),
            ),
        ]
    };

    let max_health = vitals(&shard, subject).1;
    let sent = health_after(&mut own, &units, || {
        set_health(&shard, subject, max_health / 2)
    });
    assert_eq!(
        sent,
        sorted(solo(subject, own_id)),
        "a stranger sees a percent"
    );

    let sent = health_after(&mut own, &units, || {
        shard.assert_call(
            "debug_force_cast",
            &[&subject.to_string(), &STAMINA_BUFF.to_string()],
        );
    });
    assert_ne!(
        vitals(&shard, subject).1,
        max_health,
        "Stamina must raise maximum health"
    );
    assert_eq!(
        sent,
        sorted(solo(subject, own_id)),
        "vmangos Unit::SetMaxHealth sends health with the new maximum"
    );

    // Unlike a normal damage update, a roster refresh sends one combined
    // projection per viewer, without a preliminary percentage for party members.
    let refresh = |together: bool| {
        sorted(units.into_iter().flat_map(|unit| {
            let (health, max_health) = vitals(&shard, unit);
            [(subject, own_id), (viewer, other_id)].map(|(recipient, connection)| {
                let values = if together || recipient == unit {
                    (Some(health), Some(max_health))
                } else {
                    hidden(health, max_health)
                };
                (unit, HealthDelivery::Connection(connection), values)
            })
        }))
    };
    group_op(&shard, 0, subject, viewer);
    let sent = health_after(&mut own, &units, || {
        group_op(&shard, 1, viewer, 0);
    });
    assert_eq!(
        sent,
        refresh(true),
        "vmangos Group::BroadcastGroupUpdate shows each member's health to the other"
    );

    let health = vitals(&shard, subject).1 / 3;
    let sent = health_after(&mut own, &units, || set_health(&shard, subject, health));
    assert_eq!(
        sent,
        sorted(party(subject)),
        "a party member sees the health itself"
    );

    let sent = health_after(&mut own, &units, || {
        group_op(&shard, 3, viewer, 0);
    });
    assert_eq!(sent, refresh(false), "a former member sees a percent again");

    let sent = health_after(&mut own, &units, || {
        mirror_group(&shard, 900, &[(subject, 100), (viewer, 100)]);
    });
    assert_eq!(
        sent,
        refresh(true),
        "a mirrored roster shows each member's health to the other"
    );
    let sent = health_after(&mut own, &units, || {
        mirror_group(&shard, 901, &[(viewer, 101)])
    });
    assert_eq!(
        sent,
        refresh(false),
        "the member left behind in the old group sees a percent again"
    );
}

/// Pushes a Realm roster for `group_id` whose members carry their membership revisions.
fn mirror_group(shard: &Standalone, group_id: u64, members: &[(u64, u64)]) {
    let guids: Vec<u64> = members.iter().map(|(guid, _)| *guid).collect();
    let partitions: Vec<_> = members
        .iter()
        .map(|&(guid, revision)| {
            json!({
                "character_guid": guid, "group_id": group_id,
                "membership_revision": revision, "member_active": true,
                "map_id": 0, "instance_id": 0, "locator_revision": 0,
                "state": {"unknown": []},
            })
        })
        .collect();
    let args = [
        group_id.to_string(),
        guids[0].to_string(),
        "3".into(),
        "2".into(),
        "0".into(),
        json!(guids).to_string(),
        lyracore_test_support::actor(0),
        json!(partitions).to_string(),
        "1".into(),
        "0".into(),
        json!(vec![0u8; guids.len()]).to_string(),
    ];
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    shard.assert_call("sync_group_mirror", &args);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn creature_health_is_a_percent_and_a_pets_owner_sees_it_in_full() {
    let (shard, owner, _) = fixture("native-creature-health");
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    shard.assert_sql(&format!(
        "UPDATE game_character SET x = 0, y = 0, z = 0 WHERE guid = {owner}"
    ));
    let mut own = enter(&shard, owner);
    let own_id = own.connection_id();
    shard.assert_call(
        "debug_spawn_at_feet",
        &[&owner.to_string(), &TEST_WOLF_ENTRY.to_string(), "3"],
    );
    let wolf: u64 = shard.query_rows(&format!(
        "SELECT guid FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY} AND x = 3"
    ))[0]["guid"]
        .parse()
        .unwrap();
    let max_health = vitals(&shard, wolf).1;

    let sent = health_after(&mut own, &[wolf], || {
        set_health(&shard, wolf, max_health / 3)
    });
    assert_eq!(
        sent,
        [(
            wolf,
            HealthDelivery::Aoi { except: None },
            hidden(max_health / 3, max_health)
        )],
        "every viewer sees a creature's health as a percent"
    );

    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET owner_guid = {owner} WHERE guid = {wolf}"
    ));
    let health = max_health / 2;
    let sent = health_after(&mut own, &[wolf], || set_health(&shard, wolf, health));
    assert_eq!(
        sent,
        sorted(vec![
            (
                wolf,
                HealthDelivery::aoi_except(own_id),
                hidden(health, max_health)
            ),
            (
                wolf,
                HealthDelivery::Connection(own_id),
                (Some(health), Some(max_health))
            ),
        ]),
        "a pet's owner sees its health; a stranger sees a percent"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_auras_stacks_and_charges_reach_viewers_as_its_applications() {
    use lyracore_shared::spell::taxonomy::{
        A_MOD_RESISTANCE, A_MOD_STAT, P_SCHOOL_MASK, RESIST_ARMOR, STAT_STA, T_SELF,
    };
    const STACKING: u32 = 5_090_420;
    const CHARGED: u32 = 5_090_421;
    const PROC_FLAG_TAKEN_MELEE_HIT: u32 = 0x8;
    const NATURE: u8 = 8;

    let (shard, subject, _) = fixture("native-aura-applications");
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    shard.assert_sql(&format!(
        "UPDATE game_character SET x = 0, y = 0, z = 0 WHERE guid = {subject}"
    ));
    shard.insert_rows(
        "game_spell",
        &[
            &[
                ("spell_id", &STACKING),
                ("name", &"Stacking fixture"),
                ("school_mask", &1),
                ("duration_ms", &600_000),
                ("max_stacks", &5),
                ("spell_level", &1),
            ],
            &[
                ("spell_id", &CHARGED),
                ("name", &"Charged fixture"),
                ("school_mask", &NATURE),
                ("duration_ms", &600_000),
                ("spell_level", &1),
                ("proc_flags", &PROC_FLAG_TAKEN_MELEE_HIT),
                ("proc_chance", &100),
                ("proc_charges", &3),
            ],
        ],
    );
    shard.insert_rows(
        "game_spell_effect",
        &[
            &[
                ("id", &(STACKING * 4)),
                ("spell_id", &STACKING),
                ("kind", &A_MOD_STAT),
                ("base_points", &10),
                ("target", &T_SELF),
                ("p_0", &STAT_STA),
                ("p_0_kind", &1),
            ],
            &[
                ("id", &(CHARGED * 4)),
                ("spell_id", &CHARGED),
                ("kind", &A_MOD_RESISTANCE),
                ("base_points", &10),
                ("target", &T_SELF),
                ("p_0", &RESIST_ARMOR),
                ("p_0_kind", &P_SCHOOL_MASK),
            ],
        ],
    );
    let mut own = enter(&shard, subject);
    let wolf = spawn_wolf(&shard, subject, "40");
    let slot = |spell: u32| -> u8 {
        shard.query_rows(&format!(
            "SELECT slot FROM game_aura WHERE target_guid = {subject} AND spell_id = {spell}"
        ))[0]["slot"]
            .parse()
            .unwrap()
    };

    let packets = force_cast(&mut own, subject, STACKING);
    let stack_slot = slot(STACKING);
    let fields = aura_fields(&packets, subject);
    assert!(fields.contains(&(47 + u16::from(stack_slot), STACKING)));
    assert!(fields.iter().all(|&(index, _)| index < 113));

    // Build 5875 sends only changed words, with four count-minus-one bytes per word.
    let applications = |packets: &[NativePacket]| {
        aura_fields(packets, subject)
            .into_iter()
            .filter(|&(index, _)| index >= 113)
            .collect::<Vec<_>>()
    };
    let field = |slot: u8| 113 + u16::from(slot / 4);
    let byte = |slot: u8, value: u32| value << (slot % 4 * 8);
    let packets = force_cast(&mut own, subject, STACKING);
    assert_eq!(
        applications(&packets),
        [(field(stack_slot), byte(stack_slot, 1))],
        "vmangos SpellAuraHolder::SetStackAmount sends two stacks as 1"
    );

    let packets = force_cast(&mut own, subject, CHARGED);
    let charge_slot = slot(CHARGED);
    assert_ne!(stack_slot, charge_slot);
    let charge_word = |value| {
        let mut word = byte(charge_slot, value);
        if field(stack_slot) == field(charge_slot) {
            word |= byte(stack_slot, 1);
        }
        (field(charge_slot), word)
    };
    assert_eq!(
        applications(&packets),
        [charge_word(2)],
        "vmangos SpellAuraHolder::_AddSpellAuraHolder sends three charges as 2"
    );

    shard.assert_call("debug_advance_virtual_clock", &["50000"]);
    let damage = relay_call(&mut own, "debug_apply_damage", json!([subject, 1, wolf]));
    assert!(
        applications(&damage).is_empty(),
        "victim procs are deferred"
    );
    // Victim procs run on the first 800 ms unit update. One 50 ms step elapsed before the hit.
    let mut packets = Vec::new();
    for _ in 1..16 {
        packets.extend(relay_call(
            &mut own,
            "debug_advance_virtual_clock",
            json!([50_000]),
        ));
    }
    assert_eq!(slot(STACKING), stack_slot);
    assert_eq!(slot(CHARGED), charge_slot);
    assert_eq!(
        applications(&packets),
        [charge_word(1)],
        "dropping a charge leaves two charges and preserves the stacking Aura"
    );
}

const RELAY_THREE_EFFECTS: u32 = 5_090_430;
const RELAY_SELF_CURSED: u32 = 5_090_431;
const RELAY_SHORT_A: u32 = 5_090_432;
const RELAY_SHORT_B: u32 = 5_090_433;
const RELAY_PARENT: u32 = 5_090_434;
const RELAY_CHILD: u32 = 5_090_435;
const RELAY_BLINK: u32 = 5_090_436;
const RELAY_HASTE: u32 = 5_090_437;
const RELAY_ROOTS: u32 = 5_090_438;
const RELAY_MODS: u32 = 5_090_439;
const RELAY_STRIKE: u32 = 5_090_440;
const RESURRECTION_SICKNESS: u32 = 15007;

/// One fixture effect: index, kind, target, base points, p0, p0 kind, p1, trigger spell, radius.
type RelayEffect = (u8, u8, u8, i32, i32, u8, i32, u32, u32);

/// One fixture spell: id, name, duration, dispel type, cast flags and effects.
type RelaySpell = (u32, &'static str, u32, u8, u32, Vec<RelayEffect>);

fn stage_relay_spells(shard: &Standalone) {
    use lyracore_shared::spell::taxonomy::{
        A_CONTROL, A_MOD_RESISTANCE, A_MOD_SPEED, A_MOD_STAT, A_SPELLMOD_FLAT,
        CAST_FLAG_ALWAYS_HIT, CAST_FLAG_IGNORE_RESISTANCES, E_BLINK, E_DAMAGE, E_DISPEL, E_TRIGGER,
        M_ROOT, P_MECHANIC, P_SCHOOL_MASK, P_SPEED_KIND, P_SPELLMOD_OP, RESIST_ARMOR, SPEED_MOVE,
        SPELLMOD_OP_DAMAGE, STAT_STA, STAT_STR, T_SELF, T_TARGET_ENEMY,
    };
    const DISPEL_CURSE: u8 = 2;
    let (sta, str_) = (i32::from(STAT_STA), i32::from(STAT_STR));
    let stat = |index, stat| (index, A_MOD_STAT, T_SELF, 10, stat, 1, 0, 0, 0);
    let speed = |index| {
        let run = i32::from(SPEED_MOVE);
        (index, A_MOD_SPEED, T_SELF, 20, run, P_SPEED_KIND, 0, 0, 0)
    };
    let root = |index| (index, A_CONTROL, T_SELF, 0, M_ROOT, P_MECHANIC, 0, 0, 0);
    let modifier = |index| {
        let op = SPELLMOD_OP_DAMAGE;
        (
            index,
            A_SPELLMOD_FLAT,
            T_SELF,
            5,
            op,
            P_SPELLMOD_OP,
            1,
            0,
            0,
        )
    };
    let armor = i32::from(RESIST_ARMOR);
    let strike = CAST_FLAG_ALWAYS_HIT | CAST_FLAG_IGNORE_RESISTANCES;
    // Distinct names: spells that share a name replace each other as ranks.
    let spells: Vec<RelaySpell> = vec![
        (
            RELAY_THREE_EFFECTS,
            "Relay three effects",
            600_000,
            0,
            0,
            vec![
                stat(0, sta),
                stat(1, str_),
                (
                    2,
                    A_MOD_RESISTANCE,
                    T_SELF,
                    10,
                    armor,
                    P_SCHOOL_MASK,
                    0,
                    0,
                    0,
                ),
            ],
        ),
        (
            RELAY_SELF_CURSED,
            "Relay self cursed",
            600_000,
            DISPEL_CURSE,
            0,
            vec![
                stat(0, sta),
                (1, E_DISPEL, T_SELF, 0, i32::from(DISPEL_CURSE), 0, 0, 0, 0),
            ],
        ),
        (
            RELAY_SHORT_A,
            "Relay short A",
            100,
            0,
            0,
            vec![stat(0, sta), stat(1, str_)],
        ),
        (
            RELAY_SHORT_B,
            "Relay short B",
            100,
            0,
            0,
            vec![stat(0, sta), stat(1, str_)],
        ),
        (
            RELAY_PARENT,
            "Relay parent",
            600_000,
            0,
            0,
            vec![
                stat(0, sta),
                (1, E_TRIGGER, T_SELF, 0, 0, 0, 0, RELAY_CHILD, 0),
            ],
        ),
        (
            RELAY_CHILD,
            "Relay child",
            600_000,
            0,
            0,
            vec![stat(0, str_)],
        ),
        (
            RELAY_BLINK,
            "Relay blink",
            600_000,
            0,
            0,
            vec![stat(0, sta), (1, E_BLINK, T_SELF, 0, 0, 0, 0, 0, 150)],
        ),
        (
            RELAY_HASTE,
            "Relay haste",
            600_000,
            0,
            0,
            vec![speed(0), speed(1)],
        ),
        (
            RELAY_ROOTS,
            "Relay roots",
            600_000,
            0,
            0,
            vec![root(0), root(1)],
        ),
        (
            RELAY_MODS,
            "Relay modifiers",
            600_000,
            0,
            0,
            vec![modifier(0), modifier(1)],
        ),
        (
            RELAY_STRIKE,
            "Relay strike",
            600_000,
            0,
            strike,
            vec![
                (0, A_MOD_STAT, T_TARGET_ENEMY, -5, sta, 1, 0, 0, 0),
                (1, E_DAMAGE, T_TARGET_ENEMY, 10, 0, 0, 0, 0, 0),
            ],
        ),
    ];
    for (spell_id, name, duration_ms, dispel_type, cast_flags, effects) in spells {
        shard.insert_row(
            "game_spell",
            &[
                ("spell_id", &spell_id),
                ("name", &name),
                ("school_mask", &1),
                ("duration_ms", &duration_ms),
                ("spell_level", &1),
                ("range_yd", &30),
                ("dispel_type", &dispel_type),
                ("cast_flags", &cast_flags),
                ("visual_id", &u32::from(spell_id == RELAY_CHILD)),
            ],
        );
        for (index, kind, target, base_points, p0, p0_kind, p1, trigger, radius) in effects {
            shard.insert_row(
                "game_spell_effect",
                &[
                    ("id", &(u64::from(spell_id) * 4 + u64::from(index))),
                    ("spell_id", &spell_id),
                    ("effect_index", &index),
                    ("kind", &kind),
                    ("base_points", &base_points),
                    ("target", &target),
                    ("p_0", &p0),
                    ("p_0_kind", &p0_kind),
                    ("p_1", &p1),
                    ("trigger_spell", &trigger),
                    ("radius_yd", &radius),
                ],
            );
        }
    }
}

/// The UNIT_FIELD_AURA words of each object in an UPDATE_OBJECT: its kind (0 VALUES, 2 or 3
/// CREATE), guid and the spell of each slot, zero where the object carries no word.
fn aura_objects(packet: &NativePacket) -> Vec<(u64, u64, Vec<u32>)> {
    use wire_client::decode::Field;

    if packet.opcode != Some(169) {
        return Vec::new();
    }
    let decoded = wire_client::decode::decode(0x00a9, &packet.body).unwrap();
    let Some(Field::List(objects)) = decoded.fields.get("objects") else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for object in objects {
        let Field::Object(object) = object else {
            continue;
        };
        let (Some(&Field::Unsigned(kind)), Some(&Field::Guid(guid)), Some(Field::Object(values))) =
            (object.get("kind"), object.get("guid"), object.get("values"))
        else {
            continue;
        };
        let words: Vec<Option<u32>> = (47..95)
            .map(|index| match values.get(&format!("field_{index}")) {
                Some(Field::Unsigned(value)) => Some(u32::try_from(*value).unwrap()),
                _ => None,
            })
            .collect();
        if words.iter().any(Option::is_some) {
            found.push((
                kind,
                guid,
                words.into_iter().map(Option::unwrap_or_default).collect(),
            ));
        }
    }
    found
}

/// Each Aura VALUES in `packets`, as the unit and its UNIT_FIELD_AURA words.
fn aura_values(packets: &[NativePacket]) -> Vec<(u64, Vec<u32>)> {
    packets
        .iter()
        .filter(|packet| matches!(packet.audience, NativeAudience::Aoi { .. }))
        .flat_map(aura_objects)
        .filter(|(kind, _, _)| *kind == 0)
        .map(|(_, guid, words)| (guid, words))
        .collect()
}

const SMSG_SPELL_GO: u16 = 0x0132;
const SMSG_UPDATE_AURA_DURATION: u16 = 0x0137;
const SMSG_SPELLNONMELEEDAMAGELOG: u16 = 0x0250;
const SMSG_FORCE_RUN_SPEED_CHANGE: u16 = 0x00e2;
const SMSG_FORCE_MOVE_ROOT: u16 = 0x00e8;
const SMSG_SET_FLAT_SPELL_MODIFIER: u16 = 0x0266;

fn count_opcode(packets: &[NativePacket], opcode: u16) -> usize {
    packets
        .iter()
        .filter(|packet| packet.opcode == Some(opcode))
        .count()
}

fn relay_fixture(name: &str) -> (Standalone, u64, ReducerConnection) {
    let (shard, subject, _) = fixture(name);
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    shard.assert_sql(&format!(
        "UPDATE game_character SET x = 0, y = 0, z = 0, orientation = 0 WHERE guid = {subject}"
    ));
    stage_relay_spells(&shard);
    let mut own = enter(&shard, subject);
    own.drain_packets();
    (shard, subject, own)
}

fn relay_call(
    own: &mut ReducerConnection,
    reducer: &str,
    args: serde_json::Value,
) -> Vec<NativePacket> {
    own.drain_packets();
    own.call(reducer, args).unwrap();
    own.drain_packets()
}

fn force_cast(own: &mut ReducerConnection, caster: u64, spell_id: u32) -> Vec<NativePacket> {
    relay_call(own, "debug_force_cast", json!([caster, spell_id]))
}

fn spawn_wolf(shard: &Standalone, subject: u64, offset: &str) -> u64 {
    shard.assert_call(
        "debug_spawn_at_feet",
        &[&subject.to_string(), &TEST_WOLF_ENTRY.to_string(), offset],
    );
    shard.query_rows(&format!(
        "SELECT guid FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY} AND x = {offset}"
    ))[0]["guid"]
        .parse()
        .unwrap()
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn ranged_launch_without_equipment_keeps_ammo_fields_for_every_viewer() {
    let (shard, subject, mut own) = relay_fixture("spell-packets-ranged");
    shard.assert_sql(&format!(
        "UPDATE game_spell SET attributes = 2 WHERE spell_id = {RELAY_THREE_EFFECTS}"
    ));
    let packets = force_cast(&mut own, subject, RELAY_THREE_EFFECTS);
    let result = packets.iter().find(|p| p.opcode == Some(0x130)).unwrap();
    assert_eq!(
        result.audience,
        NativeAudience::Connection(own.connection_id())
    );
    assert_eq!(
        result.body,
        [&RELAY_THREE_EFFECTS.to_le_bytes()[..], &[0]].concat()
    );
    for (opcode, flags) in [(0x131, 0x22u16), (SMSG_SPELL_GO, 0x120)] {
        let packet = packets.iter().find(|p| p.opcode == Some(opcode)).unwrap();
        assert!(
            matches!(packet.audience, NativeAudience::Aoi {entity_guid, exclude_connection: None, ..} if entity_guid == subject)
        );
        let body = &packet.body;
        let offset = 2
            * (1 + subject
                .to_le_bytes()
                .iter()
                .filter(|&&byte| byte != 0)
                .count());
        assert_eq!(
            &body[offset..offset + 4],
            &RELAY_THREE_EFFECTS.to_le_bytes()
        );
        assert_eq!(&body[offset + 4..offset + 6], &flags.to_le_bytes());
        if opcode == 0x131 {
            // Row 18 imports as instant. A ranged launch must not add another 500 ms.
            assert_eq!(&body[offset + 6..offset + 10], &0u32.to_le_bytes());
        }
        assert_eq!(&body[body.len() - 8..], &[0; 8]);
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn agility_changes_and_expiry_send_the_stat_and_its_armor_together() {
    use lyracore_shared::spell::taxonomy::{
        A_MOD_STAT, A_MOD_STAT_PCT, P_STAT_ID, STAT_AGI, T_SELF,
    };
    let (shard, subject, mut own) = relay_fixture("agility-armor");
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET agility = 80 WHERE guid = {subject}"
    ));
    for (id, kind, points, expected) in [
        (8117u32, A_MOD_STAT, 13, 93u32),
        (5_146_901, A_MOD_STAT_PCT, 25, 100),
        (5_146_902, A_MOD_STAT, -10, 70),
    ] {
        shard.insert_row(
            "game_spell",
            &[
                ("spell_id", &id),
                ("name", &"Agility"),
                ("duration_ms", &1000),
                ("gcd_ms", &0),
            ],
        );
        shard.insert_row(
            "game_spell_effect",
            &[
                ("id", &(u64::from(id) * 4)),
                ("spell_id", &id),
                ("kind", &kind),
                ("target", &T_SELF),
                ("base_points", &points),
                ("p_0", &STAT_AGI),
                ("p_0_kind", &P_STAT_ID),
            ],
        );
        let applied = fields(force_cast(&mut own, subject, id), subject);
        let mut expired = std::collections::BTreeMap::new();
        for _ in 0..21 {
            expired.extend(fields(
                relay_call(&mut own, "debug_advance_virtual_clock", json!([50_000])),
                subject,
            ));
        }
        assert_eq!(applied.get(&151), Some(&expected), "spell {id}");
        assert_eq!(expired.get(&151), Some(&80), "spell {id}");
        assert_eq!(
            applied[&155] + 160,
            expired[&155] + 2 * expected,
            "spell {id}"
        );
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn fortitude_refuses_the_weaker_npc_rank_after_spell_go_without_a_second_duration() {
    use lyracore_shared::spell::taxonomy::{
        A_MOD_STAT, CAST_FLAG_ALWAYS_HIT, P_STAT_ID, STAT_STA, T_TARGET_ANY,
    };
    let (shard, subject, mut own) = relay_fixture("fortitude-ranks");
    let npc = spawn_wolf(&shard, subject, "2");
    for (id, points) in [(23948u32, 54), (23947, 43)] {
        shard.insert_row(
            "game_spell",
            &[
                ("spell_id", &id),
                ("name", &"Power Word: Fortitude"),
                ("family_name", &6),
                ("family_flags", &8),
                ("visual_id", &278),
                (
                    "single_target_key",
                    &lyracore_shared::spell_custom::single_target_key(6, 685, 0),
                ),
                ("duration_ms", &1800000),
                ("range_yd", &30),
                ("cast_flags", &CAST_FLAG_ALWAYS_HIT),
            ],
        );
        shard.insert_row(
            "game_spell_effect",
            &[
                ("id", &(u64::from(id) * 4)),
                ("spell_id", &id),
                ("kind", &A_MOD_STAT),
                ("target", &T_TARGET_ANY),
                ("base_points", &points),
                ("p_0", &STAT_STA),
                ("p_0_kind", &P_STAT_ID),
            ],
        );
    }
    for (caster, id, durations) in [
        (npc, 23948, 1),
        (npc, 23947, 0),
        (subject, 23947, 0),
        (npc, 23948, 1),
    ] {
        let packets = relay_call(
            &mut own,
            "debug_force_cast_at",
            json!([caster, id, subject]),
        );
        assert_eq!(count_opcode(&packets, SMSG_SPELL_GO), 1, "cast {id}");
        assert_eq!(
            count_opcode(&packets, SMSG_UPDATE_AURA_DURATION),
            durations,
            "cast {id}"
        );
        let held = shard.query_rows(&format!("SELECT spell_id, amount FROM game_aura WHERE target_guid = {subject} AND (spell_id = 23947 OR spell_id = 23948)"));
        assert_eq!(held.len(), 1);
        assert_eq!(held[0]["spell_id"], "23948");
        assert_eq!(held[0]["amount"], "54");
        if id == 23947 {
            assert!(aura_values(&packets).is_empty());
        }
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn damage_to_a_preparing_player_addresses_delay_to_the_world_connection() {
    let (shard, subject, mut own) = relay_fixture("spell-packets-delay");
    // Unit::IsTargetableBy excludes a player in the opening cinematic.
    // Complete it before the wolf attempts its hostile strike.
    relay_call(
        &mut own,
        "native_world_receive",
        json!([0xfcu32, Vec::<u8>::new()]),
    );
    let wolf = spawn_wolf(&shard, subject, "3");
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET godmode = false, health = 10000, max_health = 10000 WHERE guid = {subject}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_spell SET cast_time_ms = 10000, interrupt_flags = 15 WHERE spell_id = {RELAY_THREE_EFFECTS}"
    ));
    relay_call(
        &mut own,
        "debug_begin_cast",
        json!([subject, RELAY_THREE_EFFECTS, subject]),
    );
    let packets = relay_call(
        &mut own,
        "debug_force_cast_at",
        json!([wolf, RELAY_STRIKE, subject]),
    );
    let mut delays = packets.iter().filter(|p| p.opcode == Some(0x1e2));
    let delay = delays.next().expect("direct damage pushes the cast back");
    assert!(delays.next().is_none());
    assert_eq!(
        delay.audience,
        NativeAudience::Connection(own.connection_id())
    );
    // At full cast time the clamped delay is zero, and the packet still goes out.
    assert_eq!(delay.body, [&subject.to_le_bytes()[..], &[0; 4]].concat());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_cast_with_three_effects_reaches_each_viewer_in_one_aura_values() {
    let (_shard, subject, mut own) = relay_fixture("aura-relay-three-effects");

    let packets = force_cast(&mut own, subject, RELAY_THREE_EFFECTS);

    let values = aura_values(&packets);
    assert_eq!(
        values.len(),
        1,
        "one Aura VALUES for the cast's three effect rows"
    );
    assert_eq!(values[0].0, subject);
    assert_eq!(
        values[0]
            .1
            .iter()
            .filter(|&&spell| spell == RELAY_THREE_EFFECTS)
            .count(),
        1,
        "the Aura VALUES shows the Aura in one slot"
    );
    assert_eq!(
        count_opcode(&packets, SMSG_UPDATE_AURA_DURATION),
        1,
        "one duration for the Aura's slot"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_aura_that_one_cast_applies_and_dispels_leaves_its_slot_empty() {
    let (shard, subject, mut own) = relay_fixture("aura-relay-applied-and-dispelled");

    let packets = force_cast(&mut own, subject, RELAY_SELF_CURSED);

    assert!(shard
        .query_rows(&format!(
            "SELECT id FROM game_aura WHERE spell_id = {RELAY_SELF_CURSED}"
        ))
        .is_empty());
    let mut casts = packets.iter().filter(|p| p.opcode == Some(SMSG_SPELL_GO));
    let go = casts.next().expect("the self-cast reached the client");
    assert!(casts.next().is_none());
    let mut frame = Vec::new();
    frame.extend_from_slice(&u16::try_from(go.body.len() + 2).unwrap().to_be_bytes());
    frame.extend_from_slice(&SMSG_SPELL_GO.to_le_bytes());
    frame.extend_from_slice(&go.body);
    use wow_world_messages::vanilla::opcodes::ServerOpcodeMessage;
    let ServerOpcodeMessage::SMSG_SPELL_GO(cast) =
        ServerOpcodeMessage::read_unencrypted(&mut frame.as_slice()).unwrap()
    else {
        unreachable!();
    };
    assert_eq!(cast.spell, RELAY_SELF_CURSED);
    assert_eq!(cast.hits, [wow_world_messages::Guid::new(subject)]);
    assert!(cast.misses.is_empty());
    assert!(
        aura_fields(&packets, subject).is_empty(),
        "the slot is empty before and after the cast, so no Aura fields change"
    );
    assert_eq!(
        count_opcode(&packets, SMSG_UPDATE_AURA_DURATION),
        0,
        "no duration for a slot left empty"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_aura_tick_that_ends_auras_on_three_units_sends_one_aura_values_to_each() {
    let (shard, subject, mut own) = relay_fixture("aura-relay-tick");
    let wolves = [
        spawn_wolf(&shard, subject, "3"),
        spawn_wolf(&shard, subject, "4"),
    ];
    force_cast(&mut own, subject, RELAY_SHORT_A);
    force_cast(&mut own, subject, RELAY_SHORT_B);
    for &wolf in &wolves {
        force_cast(&mut own, wolf, RELAY_SHORT_A);
    }
    let short = format!(
        "SELECT id FROM game_aura WHERE spell_id >= {RELAY_SHORT_A} AND spell_id <= {RELAY_SHORT_B}"
    );
    assert_eq!(
        shard.query_rows(&short).len(),
        8,
        "four Aura rows on the subject and two on each wolf"
    );

    let mut values = Vec::new();
    for _ in 0..21 {
        values.extend(aura_values(&relay_call(
            &mut own,
            "debug_advance_virtual_clock",
            json!([50_000]),
        )));
    }

    assert!(shard.query_rows(&short).is_empty());
    let mut units: Vec<u64> = values.iter().map(|(unit, _)| *unit).collect();
    units.sort_unstable();
    let mut expected = vec![subject, wolves[0], wolves[1]];
    expected.sort_unstable();
    assert_eq!(
        units, expected,
        "one Aura VALUES for each unit the tick changed"
    );
    assert!(values
        .iter()
        .all(|(_, words)| !words.contains(&RELAY_SHORT_A) && !words.contains(&RELAY_SHORT_B)));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_cast_that_triggers_another_sends_one_aura_values_after_both_casts() {
    let (_shard, subject, mut own) = relay_fixture("aura-relay-nested");

    let packets = force_cast(&mut own, subject, RELAY_PARENT);

    let values = aura_values(&packets);
    assert_eq!(
        values.len(),
        1,
        "the triggered cast's scope sends at the outer scope's end"
    );
    assert!(values[0].1.contains(&RELAY_PARENT) && values[0].1.contains(&RELAY_CHILD));
    let position =
        |wanted: &dyn Fn(&NativePacket) -> bool| packets.iter().rposition(wanted).unwrap();
    assert!(
        position(&|packet| packet.opcode == Some(SMSG_SPELL_GO))
            < position(&|packet| !aura_values(std::slice::from_ref(packet)).is_empty()),
        "both GOs go before the Aura VALUES"
    );
    assert_eq!(count_opcode(&packets, SMSG_SPELL_GO), 2);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_viewer_that_gains_the_unit_inside_a_scope_receives_its_create_before_its_aura_values() {
    let (shard, subject, mut own) = relay_fixture("aura-relay-new-viewer");
    let observer = add_observer(&shard, 200, 0);
    let mut viewer = enter(&shard, observer);
    let mut session = WorldSessionObserver::new(viewer.connection_id());
    own.drain_packets();
    session.received(&viewer.drain_packets());
    let grant = format!(
        "SELECT * FROM game_aoi_grant WHERE viewer_guid = {observer} AND entity_guid = {subject}"
    );
    assert!(
        shard.query_rows(&grant).is_empty(),
        "the observer starts out of range"
    );

    let packets = force_cast(&mut own, subject, RELAY_BLINK);

    assert_eq!(
        shard.query_rows(&grant).len(),
        1,
        "the Blink brings the subject into range"
    );
    let seen: Vec<(u64, Vec<u32>)> = session
        .received(&packets)
        .iter()
        .flat_map(aura_objects)
        .filter(|(_, guid, _)| *guid == subject)
        .map(|(kind, _, words)| (kind, words))
        .collect();
    let kinds: Vec<u64> = seen.iter().map(|(kind, _)| *kind).collect();
    assert!(
        matches!(kinds.as_slice(), [2 | 3, 0]),
        "the observer gets the CREATE, then the Aura VALUES: {kinds:?}"
    );
    assert!(
        seen.iter().all(|(_, words)| words.contains(&RELAY_BLINK)),
        "the CREATE and the Aura VALUES both show the Aura"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_scope_that_applies_and_refreshes_an_aura_sends_one_duration_for_its_slot() {
    let (_shard, subject, mut own) = relay_fixture("aura-relay-sickness");
    relay_call(&mut own, "debug_set_level", json!([subject, 15]));
    relay_call(&mut own, "debug_set_health", json!([subject, 0]));
    relay_call(&mut own, "debug_repop", json!([subject]));

    let packets = relay_call(&mut own, "debug_spirit_healer_res", json!([subject]));

    let durations: Vec<&NativePacket> = packets
        .iter()
        .filter(|packet| packet.opcode == Some(SMSG_UPDATE_AURA_DURATION))
        .collect();
    assert_eq!(
        durations.len(),
        1,
        "one duration for resurrection sickness's slot"
    );
    let remaining = u32::from_le_bytes(durations[0].body[1..5].try_into().unwrap());
    assert_eq!(
        remaining, 300_000,
        "vmangos gives a level 15 Character 5 minutes"
    );
    assert!(aura_values(&packets)
        .last()
        .is_some_and(|(_, words)| words.contains(&RESURRECTION_SICKNESS)));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn root_speed_and_spell_modifier_packets_go_once_for_each_cast() {
    let (_shard, subject, mut own) = relay_fixture("aura-relay-movement");

    let modifiers = force_cast(&mut own, subject, RELAY_MODS);
    let haste = force_cast(&mut own, subject, RELAY_HASTE);
    let roots = force_cast(&mut own, subject, RELAY_ROOTS);

    assert_eq!(
        count_opcode(&modifiers, SMSG_SET_FLAT_SPELL_MODIFIER),
        1,
        "two modifier rows on one bit send one modifier"
    );
    assert_eq!(count_opcode(&haste, SMSG_FORCE_RUN_SPEED_CHANGE), 1);
    assert_eq!(count_opcode(&roots, SMSG_FORCE_MOVE_ROOT), 1);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_damaging_cast_that_applies_an_aura_sends_its_aura_values_after_the_health_and_before_the_log()
{
    let (shard, subject, mut own) = relay_fixture("aura-relay-strike-order");
    let wolf = spawn_wolf(&shard, subject, "3");

    let packets = relay_call(
        &mut own,
        "debug_force_cast_at",
        json!([subject, RELAY_STRIKE, wolf]),
    );

    let mut order: Vec<&str> = Vec::new();
    for packet in &packets {
        let label = match packet.opcode {
            Some(SMSG_SPELL_GO) => Some("GO"),
            Some(SMSG_SPELLNONMELEEDAMAGELOG) => Some("damage log"),
            Some(169) if matches!(packet.audience, NativeAudience::Aoi { .. }) => {
                if aura_objects(packet)
                    .iter()
                    .any(|(_, guid, _)| *guid == wolf)
                {
                    Some("Aura VALUES")
                } else if health_values(packet, wolf) {
                    Some("health VALUES")
                } else {
                    None
                }
            }
            _ => None,
        };
        if let Some(label) = label.filter(|label| order.last() != Some(label)) {
            order.push(label);
        }
    }
    assert_eq!(
        order,
        ["GO", "health VALUES", "Aura VALUES", "damage log"],
        "the Aura Relay Scope of the cast's effects ends after the damage and before the logs"
    );
}

// UNIT_FIELD_HEALTH.
fn health_values(packet: &NativePacket, unit: u64) -> bool {
    use wire_client::decode::Field;

    let decoded = wire_client::decode::decode(0x00a9, &packet.body).unwrap();
    let Some(Field::List(objects)) = decoded.fields.get("objects") else {
        return false;
    };
    objects.iter().any(|object| {
        let Field::Object(object) = object else {
            return false;
        };
        object.get("guid") == Some(&Field::Guid(unit))
            && matches!(object.get("values"), Some(Field::Object(values)) if values.contains_key("field_22"))
    })
}

/// Changed Aura IDs, flags, levels and application counts broadcast to viewers of this unit.
fn aura_fields(packets: &[NativePacket], unit: u64) -> Vec<(u16, u32)> {
    let mut fields = Vec::new();
    for packet in packets {
        if !matches!(packet.audience, NativeAudience::Aoi { .. }) {
            continue;
        }
        let Some(opcode) = packet.opcode else {
            continue;
        };
        for update in properties::updates(opcode, &packet.body).unwrap() {
            if update.kind == 0 && update.guid == unit {
                fields.extend(update.fields.range(47..125).map(|(&i, &word)| (i, word)));
            }
        }
    }
    fields
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
enum HealthDelivery {
    Connection(u128),
    Aoi { except: Option<u128> },
}

impl HealthDelivery {
    fn aoi_except(connection: u128) -> Self {
        Self::Aoi {
            except: Some(connection),
        }
    }
}

type SentVitals = (Option<u32>, Option<u32>);

// vmangos Object::BuildValuesUpdate sends health * 100 / maximum, truncated, and 100 maximum.
fn hidden(health: u32, max_health: u32) -> SentVitals {
    (Some(health * 100 / max_health), Some(100))
}

fn sorted<T: Ord>(items: impl IntoIterator<Item = T>) -> Vec<T> {
    let mut items: Vec<T> = items.into_iter().collect();
    items.sort_unstable();
    items
}

fn vitals(shard: &Standalone, unit: u64) -> (u32, u32) {
    let row = &shard.query_rows(&format!(
        "SELECT health, max_health FROM game_world_entity WHERE guid = {unit}"
    ))[0];
    (
        row["health"].parse().unwrap(),
        row["max_health"].parse().unwrap(),
    )
}

fn set_health(shard: &Standalone, unit: u64, health: u32) {
    shard.assert_call(
        "debug_set_health",
        &[&unit.to_string(), &health.to_string()],
    );
}

fn group_op(shard: &Standalone, op: u8, actor: u64, target: u64) {
    let actor = lyracore_test_support::actor(actor);
    let (op, target) = (op.to_string(), target.to_string());
    shard.assert_call("realm_group_op", &[&op, &actor, &target, "0", "0", "0"]);
}

/// The health and maximum health VALUES that `action` sends for `units`, sorted.
fn health_after(
    connection: &mut ReducerConnection,
    units: &[u64],
    action: impl FnOnce(),
) -> Vec<(u64, HealthDelivery, SentVitals)> {
    connection.drain_packets();
    action();
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while std::time::Instant::now() < deadline {
        let rows = connection.wait_for_packets(Duration::from_secs(1)).unwrap();
        let sent = decoded_health(&rows, units);
        if !sent.is_empty() {
            for (aoi_id, unit, _, _) in sent
                .iter()
                .filter(|(_, _, delivery, _)| matches!(delivery, HealthDelivery::Aoi { .. }))
            {
                assert!(
                    sent.iter().all(|(id, other, delivery, _)| other != unit
                        || !matches!(delivery, HealthDelivery::Connection(_))
                        || id > aoi_id),
                    "the raw health of {unit} must follow its AOI percent: {sent:?}"
                );
            }
            return sorted(
                sent.into_iter()
                    .map(|(_, unit, delivery, vitals)| (unit, delivery, vitals)),
            );
        }
    }
    Vec::new()
}

fn decoded_health(
    packets: &[NativePacket],
    units: &[u64],
) -> Vec<(u64, u64, HealthDelivery, SentVitals)> {
    use wire_client::decode::Field;

    let field =
        |values: &std::collections::BTreeMap<String, Field>, name: &str| match values.get(name) {
            Some(Field::Unsigned(value)) => Some(u32::try_from(*value).unwrap()),
            _ => None,
        };
    let mut sent = Vec::new();
    for packet in packets {
        if packet.opcode != Some(169)
            || !matches!(
                packet.audience,
                NativeAudience::Connection(_) | NativeAudience::Aoi { .. }
            )
        {
            continue;
        }
        let decoded = wire_client::decode::decode(0x00a9, &packet.body).unwrap();
        let Some(Field::List(objects)) = decoded.fields.get("objects") else {
            continue;
        };
        for object in objects {
            let Field::Object(object) = object else {
                continue;
            };
            let Some(&Field::Guid(unit)) = object.get("guid") else {
                continue;
            };
            let Some(Field::Object(values)) = object.get("values") else {
                continue;
            };
            let vitals = (field(values, "field_22"), field(values, "field_28"));
            if object.get("kind") != Some(&Field::Unsigned(0))
                || !units.contains(&unit)
                || vitals == (None, None)
            {
                continue;
            }
            let delivery = match packet.audience {
                NativeAudience::Connection(connection) => HealthDelivery::Connection(connection),
                NativeAudience::Aoi {
                    entity_guid,
                    exclude_connection,
                    ..
                } => {
                    assert_eq!(entity_guid, unit, "{:?}", packet.audience);
                    HealthDelivery::Aoi {
                        except: exclude_connection,
                    }
                }
                _ => unreachable!(),
            };
            sent.push((packet.id, unit, delivery, vitals));
        }
    }
    sent
}

fn taxi_flight(name: &str, observer_x: i32) -> (Standalone, u64, u64) {
    taxi_flight_on_route(name, observer_x, 0, &[(0.0, 0.0, 0.0), (200.0, 0.0, 0.0)])
}

fn taxi_flight_on_route(
    name: &str,
    observer_x: i32,
    observer_y: i32,
    route: &[(f32, f32, f32)],
) -> (Standalone, u64, u64) {
    let (shard, passenger, _) = fixture(name);
    let &(x, y, z) = route.first().expect("taxi fixture needs a launch point");
    shard.assert_sql(&format!(
        "UPDATE game_character SET x = {x}, y = {y}, z = {z} WHERE guid = {passenger}"
    ));
    let observer = add_observer(&shard, observer_x, observer_y);
    shard.assert_call("debug_spawn_player_entity", &[&passenger.to_string()]);
    start_taxi_flight_on_route(&shard, passenger, route);
    (shard, passenger, observer)
}

fn add_observer(shard: &Standalone, x: i32, y: i32) -> u64 {
    let credentials = serde_json::to_string(&vec![0u8; 32]).unwrap();
    shard.assert_call(
        "provision_account",
        &["\"OBSERVER\"", &credentials, &credentials],
    );
    let account = shard.query_rows("SELECT id FROM game_account WHERE username = 'OBSERVER'")[0]
        ["id"]
        .clone();
    shard.assert_call(
        "create_character",
        &[
            &account,
            "\"Observer\"",
            "1",
            "1",
            "0",
            "0",
            "0",
            "0",
            "0",
            "0",
        ],
    );
    let observer: u64 = shard.query_rows("SELECT guid FROM game_character WHERE name = 'Observer'")
        [0]["guid"]
        .parse()
        .unwrap();
    shard.assert_sql(&format!(
        "UPDATE game_character SET x = {x}, y = {y} WHERE guid = {observer}"
    ));
    observer
}

fn taxi_create(
    observer: &mut WorldSessionObserver,
    packets: &[NativePacket],
    passenger: u64,
) -> Option<(
    wow_world_messages::vanilla::MovementBlock_MovementFlags_SplineEnabled,
    wow_world_messages::vanilla::Vector3d,
)> {
    use wow_world_messages::vanilla::{
        opcodes::ServerOpcodeMessage, MovementBlock_UpdateFlag_Living, Object,
    };
    observer.received(packets).iter().find_map(|packet| {
        if packet.opcode != Some(169) {
            return None;
        }
        let mut bytes = packet.body.clone();
        if !matches!(bytes.get(5), Some(2 | 3)) {
            return None;
        }
        let type_index = 7 + bytes[6].count_ones() as usize;
        if bytes.get(type_index) != Some(&4) {
            return None;
        }
        let flags_index = type_index + 1;
        assert_eq!(bytes[flags_index] & 0x70, 0x70);
        // gtker reads HAS_POSITION after LIVING, but build 5875 writes only LIVING.
        bytes[flags_index] &= !0x40;
        let mut frame = Vec::with_capacity(bytes.len() + 4);
        frame.extend_from_slice(&u16::try_from(bytes.len() + 2).unwrap().to_be_bytes());
        frame.extend_from_slice(&0x00a9u16.to_le_bytes());
        frame.extend_from_slice(&bytes);
        let ServerOpcodeMessage::SMSG_UPDATE_OBJECT(update) =
            ServerOpcodeMessage::read_unencrypted(&mut frame.as_slice()).unwrap()
        else {
            unreachable!();
        };
        update.objects.into_iter().find_map(|object| {
            let (guid3, movement2) = match object {
                Object::CreateObject {
                    guid3, movement2, ..
                }
                | Object::CreateObject2 {
                    guid3, movement2, ..
                } => (guid3, movement2),
                _ => return None,
            };
            if guid3.guid() != passenger {
                return None;
            }
            let MovementBlock_UpdateFlag_Living::Living {
                flags,
                living_position,
                ..
            } = movement2.update_flag.get_living()?
            else {
                return None;
            };
            Some((flags.get_spline_enabled()?.clone(), *living_position))
        })
    })
}

fn client_spline_position(
    spline: &wow_world_messages::vanilla::MovementBlock_MovementFlags_SplineEnabled,
    elapsed_ms: u32,
) -> [f32; 3] {
    let curve = |segment: usize, t: f32| {
        let points = &spline.nodes[segment..segment + 4];
        std::array::from_fn(|axis| {
            let value = |index: usize| match axis {
                0 => points[index].x,
                1 => points[index].y,
                _ => points[index].z,
            };
            let (a, b, c, d) = (value(0), value(1), value(2), value(3));
            b + 0.5
                * t
                * (c - a + t * (2.0 * a - 5.0 * b + 4.0 * c - d + t * (3.0 * (b - c) + d - a)))
        })
    };
    let mut from_ms = 0u32;
    let mut to_ms = 1u32;
    for segment in 0..spline.nodes.len() - 3 {
        let mut previous = curve(segment, 0.0);
        let mut length = 0.0f64;
        for step in 1..=3 {
            let current = curve(segment, step as f32 / 3.0);
            length += f64::from(
                current
                    .iter()
                    .zip(previous)
                    .map(|(next, old)| (next - old).powi(2))
                    .sum::<f32>()
                    .sqrt(),
            );
            previous = current;
        }
        to_ms = (to_ms as f32 + length as f32 * 31.25) as u32;
        if elapsed_ms < to_ms {
            let t = (elapsed_ms.saturating_sub(from_ms) as f32 / (to_ms - from_ms) as f32)
                .clamp(0.0, 1.0);
            return curve(segment, t);
        }
        from_ms = to_ms;
    }
    let last = spline.final_node;
    [last.x, last.y, last.z]
}

fn taxi_x(shard: &Standalone, guid: u64) -> f32 {
    shard.query_rows(&format!(
        "SELECT x FROM game_world_entity WHERE guid = {guid}"
    ))[0]["x"]
        .parse()
        .unwrap()
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_new_viewer_receives_the_current_taxi_spline() {
    let (shard, passenger, observer) = taxi_flight("taxi-new-viewer", 200);
    let mut viewer = enter(&shard, observer);
    let mut session = WorldSessionObserver::new(viewer.connection_id());
    session.received(&viewer.drain_packets());

    let mut spline = None;
    let mut observed = Vec::new();
    let deadline = std::time::Instant::now() + Duration::from_secs(6);
    while spline.is_none() && std::time::Instant::now() < deadline {
        let packets = viewer.wait_for_packets(Duration::from_secs(1)).unwrap();
        spline = taxi_create(&mut session, &packets, passenger);
        observed.extend(packets);
    }
    let (spline, position) = spline
        .unwrap_or_else(|| panic!("observer did not receive a taxi CREATE spline: {observed:?}"));
    let x = position.x;
    assert!((99.0..200.0).contains(&x), "taxi CREATE outside sight: {x}");
    assert_eq!(spline.nodes.len(), 4);
    assert_eq!((spline.nodes[1].x, spline.nodes[2].x), (0.0, 200.0));
    assert_eq!(spline.final_node.x, 200.0);
    assert!(spline.time_passed > 0);
    assert!(!observed.iter().any(|packet| {
        matches!(packet.audience, NativeAudience::Connection(_)) && packet.opcode == Some(221)
    }));
    assert_eq!(
        shard
            .query_rows(&format!(
                "SELECT * FROM game_aoi_grant WHERE viewer_guid = {observer} AND entity_guid = {passenger}"
            ))
            .len(),
        1
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_late_viewers_create_follows_the_authoritative_curved_flight() {
    let route = [
        (0.0, 0.0, 0.0),
        (250.0, 40.0, 0.0),
        (500.0, -40.0, 0.0),
        (750.0, 40.0, 0.0),
        (1000.0, -40.0, 0.0),
        (1250.0, 40.0, 0.0),
        (1400.0, -40.0, 0.0),
        (1550.0, 40.0, 0.0),
        (1700.0, -40.0, 0.0),
        (1850.0, 40.0, 0.0),
        (2000.0, 0.0, 0.0),
    ];
    let (shard, passenger, observer) = taxi_flight_on_route("taxi-curved-replay", 1550, 40, &route);
    let mut viewer = enter(&shard, observer);
    let mut session = WorldSessionObserver::new(viewer.connection_id());
    session.received(&viewer.drain_packets());
    let original_start: i64 = shard.query_rows(&format!(
        "SELECT started_micros FROM game_active_taxi_flight WHERE character_guid = {passenger}"
    ))[0]["started_micros"]
        .parse()
        .unwrap();
    let total_ms: u32 = shard.query_rows(&format!(
        "SELECT duration_ms FROM game_taxi_passenger_spline WHERE character_guid = {passenger}"
    ))[0]["duration_ms"]
        .parse()
        .unwrap();
    let accelerated_start = original_start - i64::from(total_ms) * 600;
    shard.assert_sql(&format!(
        "UPDATE game_active_taxi_flight SET started_micros = {accelerated_start} WHERE character_guid = {passenger}"
    ));

    let mut replay = None;
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    while replay.is_none() && std::time::Instant::now() < deadline {
        replay = taxi_create(
            &mut session,
            &viewer.wait_for_packets(Duration::from_secs(1)).unwrap(),
            passenger,
        );
    }
    let (spline, position) = replay.expect("late viewer received no flying CREATE");
    assert!(
        position.x < 1550.0,
        "viewer saw flight too late: {}",
        position.x
    );
    assert_eq!(spline.nodes.len(), route.len() + 2);
    assert_eq!(spline.nodes[1].x, 0.0);
    assert_eq!(spline.final_node.x, 2000.0);
    assert!(spline.duration >= total_ms);
    assert!(spline.time_passed > 0);

    for threshold in [1550.0, 1700.0, 1850.0] {
        let deadline = std::time::Instant::now() + Duration::from_secs(40);
        loop {
            let row = &shard.query_rows(&format!(
                "SELECT start_x,start_y,start_z,duration_ms FROM game_taxi_passenger_spline WHERE character_guid = {passenger}"
            ))[0];
            let authoritative: [f32; 3] =
                ["start_x", "start_y", "start_z"].map(|field| row[field].parse().unwrap());
            if authoritative[0] >= threshold {
                assert!(authoritative[0] < threshold + 60.0);
                let remaining_ms: u32 = row["duration_ms"].parse().unwrap();
                let elapsed_ms = spline.duration - remaining_ms;
                assert!(elapsed_ms > spline.time_passed);
                let client = client_spline_position(&spline, elapsed_ms);
                let distance = client
                    .iter()
                    .zip(authoritative)
                    .map(|(a, b)| (a - b).powi(2))
                    .sum::<f32>()
                    .sqrt();
                assert!(
                    distance <= 1.0,
                    "at {threshold} yd: client {client:?}, flight {authoritative:?}, separation {distance} yd"
                );
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "flight never reached {threshold}"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn login_near_a_flyer_replays_its_current_spline() {
    let (shard, passenger, observer) = taxi_flight("taxi-login-near-flyer", 40);
    assert!(lyracore_test_support::poll_until(
        Duration::from_secs(4),
        || { taxi_x(&shard, passenger) > 20.0 }
    ));

    let mut viewer = enter(&shard, observer);
    let mut session = WorldSessionObserver::new(viewer.connection_id());
    let (spline, position) = taxi_create(&mut session, &viewer.drain_packets(), passenger)
        .expect("login did not create the flyer with its spline");
    assert!(
        position.x > 20.0,
        "login CREATE placed flyer at {}",
        position.x
    );
    assert!(spline.time_passed > 0);
    // The stored row moves only on a flight pass, so CREATE is checked against its own spline.
    let [spline_x, ..] = client_spline_position(&spline, spline.time_passed);
    assert!(
        (position.x - spline_x).abs() <= 1.0,
        "login CREATE placed flyer at {}, its spline at {spline_x}",
        position.x
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn flyer_reconnect_resumes_from_its_saved_position() {
    let (shard, passenger, _) = taxi_flight("taxi-flyer-reconnect", 40);
    // The fixture clock is paused. Save the flight on disconnect without waiting for grace.
    shard.assert_call(
        "native_set_world_settings",
        &[r#""Welcome to LyraCore.""#, "false", "1", "false"],
    );
    let mut first = enter(&shard, passenger);
    first.drain_packets();
    drop(first);
    assert!(lyracore_test_support::poll_until(
        Duration::from_secs(5),
        || {
            shard
                .query_rows(&format!(
                    "SELECT guid FROM game_world_entity WHERE guid = {passenger}"
                ))
                .is_empty()
        }
    ));
    let saved_x: f32 = shard.query_rows(&format!(
        "SELECT x FROM game_character WHERE guid = {passenger}"
    ))[0]["x"]
        .parse()
        .unwrap();
    std::thread::sleep(Duration::from_millis(900));

    let mut second = enter(&shard, passenger);
    let world_x = taxi_x(&shard, passenger);
    let rows = second.drain_packets();
    let mut session = WorldSessionObserver::new(second.connection_id());
    assert!(taxi_create(&mut session, &rows, passenger).is_none());
    let packets = decoded_taxi_entry_packets(&rows);
    assert!(packets.iter().any(|packet| packet.opcode == 0x016e));
    assert!(packets.iter().any(|packet| packet.opcode == 0x00dd));
    assert!(
        (world_x - saved_x).abs() < 5.0,
        "saved {saved_x}, reconnected {world_x}"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn permanent_taxi_abort_sends_dismount_result() {
    let (shard, passenger, _) = taxi_flight("taxi-abort-dismount", 40);
    let mut connection = enter(&shard, passenger);
    connection.drain_packets();
    shard.assert_sql("DELETE FROM game_taxi_path_node WHERE id = 5090994");
    assert!(lyracore_test_support::poll_until(
        Duration::from_secs(5),
        || shard
            .query_rows(&format!(
            "SELECT character_guid FROM game_active_taxi_flight WHERE character_guid = {passenger}"
        ))
            .is_empty()
    ));
    // An earlier movement transaction can arrive ahead of the abort.
    let mut rows = Vec::new();
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while std::time::Instant::now() < deadline {
        let batch = connection
            .wait_for_packets(deadline.saturating_duration_since(std::time::Instant::now()))
            .unwrap();
        let done = batch.iter().any(|p| p.opcode == Some(367));
        rows.extend(batch);
        if done {
            break;
        }
    }
    assert!(
        rows.iter().any(|packet| {
            matches!(packet.audience, NativeAudience::Connection(_))
                && packet.opcode == Some(367)
                && packet.body == [3, 0, 0, 0]
        }),
        "permanent abort sent no successful dismount result: {rows:?}"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn taxi_landing_sends_a_position_correction_after_dismount() {
    use wire_client::decode::Field;

    let (shard, passenger, _) = fixture("taxi-landing-correction");
    shard.assert_call("debug_spawn_player_entity", &[&passenger.to_string()]);
    let mut connection = enter(&shard, passenger);
    connection.drain_packets();
    start_taxi_flight(&shard, passenger, 32);

    let mut direct = Vec::new();
    let deadline = std::time::Instant::now() + Duration::from_secs(8);
    while !direct.iter().any(|(opcode, _)| *opcode == 199) && std::time::Instant::now() < deadline {
        for row in connection.wait_for_packets(Duration::from_secs(1)).unwrap() {
            if let (NativeAudience::Connection(_), Some(opcode)) = (row.audience, row.opcode) {
                let decoded =
                    (opcode == 199).then(|| packet(&row, connection.connection_id(), opcode));
                direct.push((opcode, decoded));
            }
        }
    }

    let dismount = direct
        .iter()
        .position(|(opcode, _)| *opcode == 367)
        .unwrap();
    let correction = direct
        .iter()
        .position(|(opcode, _)| *opcode == 199)
        .unwrap();
    assert!(
        dismount < correction,
        "landing correction preceded dismount"
    );
    let fields = &direct[correction].1.as_ref().unwrap().fields;
    assert_eq!(fields.get("guid"), Some(&Field::Guid(passenger)));
    assert_eq!(fields.get("flags"), Some(&Field::Unsigned(0)));
    let Some(Field::Object(position)) = fields.get("position") else {
        panic!("landing correction has no position");
    };
    assert_eq!(position.get("x"), Some(&Field::Float(32.0)));
    assert_eq!(position.get("y"), Some(&Field::Float(0.0)));
    assert_eq!(position.get("z"), Some(&Field::Float(0.0)));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn taxi_crosses_capital_and_zone_boundaries_with_area_data() {
    use std::collections::BTreeMap;
    use wire_client::decode::Field;

    let (shard, passenger, _) = fixture("taxi-zone-boundaries");
    shard.insert_rows(
        "game_area",
        &[
            &[
                ("id", &1519),
                ("area_bit", &1),
                ("flags", &256),
                ("faction_group", &2),
                ("name", &"Stormwind"),
            ],
            &[
                ("id", &12),
                ("area_bit", &2),
                ("faction_group", &2),
                ("name", &"Elwynn Forest"),
            ],
            &[
                ("id", &40),
                ("area_bit", &3),
                ("faction_group", &2),
                ("name", &"Westfall"),
            ],
        ],
    );
    let y_cell = lyracore_shared::terrain::cell_index(0.0).unwrap();
    let mut areas = BTreeMap::new();
    for x in (0..=200).step_by(5) {
        let cell = lyracore_shared::terrain::cell_index(x as f32).unwrap();
        let area = if x < 50 {
            1519
        } else if x < 125 {
            12
        } else {
            40
        };
        areas.entry(cell).or_insert(area);
    }
    let cells = areas
        .into_iter()
        .map(|(cell, area)| taxi_route::terrain_cell(area, (cell, y_cell)))
        .collect::<Vec<_>>()
        .join(",");
    shard.assert_call("debug_put_terrain_cells", &["0", &format!("[{cells}]")]);
    shard.assert_sql(&format!(
        "UPDATE game_character SET x = 0, y = 0, z = 0, zone_id = 0 WHERE guid = {passenger}"
    ));

    let mut connection = enter(&shard, passenger);
    connection.drain_packets();
    let starting = shard.query_rows(&format!(
        "SELECT zone_id,resting,player_flags FROM game_world_entity WHERE guid = {passenger}"
    ));
    assert_eq!(starting[0]["zone_id"], "1519");
    assert_eq!(starting[0]["resting"], "true");
    assert_eq!(starting[0]["player_flags"], "32");

    start_taxi_flight(&shard, passenger, 200);
    let mut zones = Vec::new();
    let mut weather = 0;
    let mut rest_flags = Vec::new();
    let deadline = std::time::Instant::now() + Duration::from_secs(12);
    while std::time::Instant::now() < deadline
        && (zones.len() < 2 || weather < 2 || rest_flags.is_empty())
    {
        for row in connection.wait_for_packets(Duration::from_secs(1)).unwrap() {
            let Some(opcode) = row.opcode else {
                continue;
            };
            let connection_bound = matches!(row.audience, NativeAudience::Connection(_));
            if connection_bound && opcode == 706 {
                let decoded = packet(&row, connection.connection_id(), opcode);
                if let Some(Field::Unsigned(zone)) = decoded.fields.get("zone") {
                    zones.push(*zone);
                }
            } else if connection_bound && opcode == 756 {
                weather += 1;
            } else if opcode == 169 {
                let decoded = wire_client::decode::decode(opcode, &row.body).unwrap();
                if let Some(Field::List(objects)) = decoded.fields.get("objects") {
                    for object in objects {
                        if let Field::Object(object) = object {
                            if let Some(Field::Object(values)) = object.get("values") {
                                if let Some(Field::Unsigned(flags)) = values.get("field_190") {
                                    rest_flags.push(*flags);
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    assert_eq!(zones, [12, 40]);
    assert_eq!(weather, 2);
    assert_eq!(rest_flags, [0]);
    let ending = shard.query_rows(&format!(
        "SELECT zone_id,resting,player_flags FROM game_world_entity WHERE guid = {passenger}"
    ));
    assert_eq!(ending[0]["zone_id"], "40");
    assert_eq!(ending[0]["resting"], "false");
    assert_eq!(ending[0]["player_flags"], "0");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn rest_area_rejects_hostile_characters_in_an_enemy_capital() {
    let (shard, alliance, account) = fixture("capital-rest-teams");
    shard.assert_call(
        "create_character",
        &[
            &account,
            "\"Horde\"",
            "2",
            "1",
            "0",
            "0",
            "0",
            "0",
            "0",
            "0",
        ],
    );
    let horde: u64 = shard.query_rows("SELECT guid FROM game_character WHERE name = 'Horde'")[0]
        ["guid"]
        .parse()
        .unwrap();
    shard.insert_row(
        "game_area",
        &[
            ("id", &1519),
            ("area_bit", &1),
            ("flags", &256),
            ("faction_group", &2),
            ("name", &"Stormwind"),
        ],
    );
    let cell = lyracore_shared::terrain::cell_index(0.0).unwrap();
    shard.assert_call(
        "debug_put_terrain_cells",
        &[
            "0",
            &format!("[{}]", taxi_route::terrain_cell(1519, (cell, cell))),
        ],
    );

    let rest = |guid| {
        shard.query_rows(&format!(
            "SELECT resting,player_flags,unit_flags FROM game_world_entity WHERE guid = {guid}"
        ))[0]
            .clone()
    };
    let unit_flags = |guid| rest(guid)["unit_flags"].parse::<u32>().unwrap();
    let mut spawned_flags = Vec::new();
    for guid in [alliance, horde] {
        shard.assert_call("debug_spawn_player_entity", &[&guid.to_string()]);
        spawned_flags.push(unit_flags(guid));
        shard.assert_call("debug_check_rest_at", &[&guid.to_string(), "0", "0", "0"]);
    }
    assert_eq!(rest(alliance)["resting"], "true");
    assert_eq!(rest(alliance)["player_flags"], "32");
    assert_eq!(unit_flags(alliance), spawned_flags[0]);
    assert_eq!(rest(horde)["resting"], "false");
    assert_eq!(rest(horde)["player_flags"], "0");
    // vmangos Player::UpdateZone flags a Character in the enemy team's capital.
    assert_eq!(
        unit_flags(horde),
        spawned_flags[1] | lyracore_shared::constants::unit_flags::PVP
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn rest_area_rejects_a_flyer_above_the_goldshire_inn() {
    use std::collections::BTreeSet;

    let (shard, passenger, _) = fixture("inn-overflight");
    shard.insert_row(
        "game_area_trigger",
        &[
            ("id", &5090902),
            ("x", &-9464),
            ("y", &42),
            ("z", &56),
            ("radius", &20),
        ],
    );
    shard.insert_row("game_tavern_area_trigger", &[("trigger_id", &5090902)]);
    shard.insert_row(
        "game_area",
        &[
            ("id", &12),
            ("area_bit", &1),
            ("faction_group", &2),
            ("name", &"Elwynn Forest"),
        ],
    );
    let y_cell = lyracore_shared::terrain::cell_index(42.0).unwrap();
    let cells = (-9500..=-9440)
        .step_by(5)
        .map(|x| lyracore_shared::terrain::cell_index(x as f32).unwrap())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .map(|x_cell| taxi_route::terrain_cell(12, (x_cell, y_cell)))
        .collect::<Vec<_>>()
        .join(",");
    shard.assert_call("debug_put_terrain_cells", &["0", &format!("[{cells}]")]);
    shard.assert_sql(&format!(
        "UPDATE game_character SET map_id = 0, x = -9500, y = 42, z = 1000 WHERE guid = {passenger}"
    ));
    let _connection = enter(&shard, passenger);
    let route = std::iter::once((-9500.0, 42.0, 1000.0))
        .chain((0..20).map(|index| {
            if index % 2 == 0 {
                (-9470.0, 42.0, 1000.0)
            } else {
                (-9458.0, 42.0, 1000.0)
            }
        }))
        .collect::<Vec<_>>();
    start_taxi_flight_on_route(&shard, passenger, &route);
    assert!(lyracore_test_support::poll_until(
        Duration::from_secs(5),
        || {
            let row = &shard.query_rows(&format!(
                "SELECT x,z FROM game_world_entity WHERE guid = {passenger}"
            ))[0];
            (row["x"].parse::<f32>().unwrap() + 9464.0).abs() < 10.0
        }
    ));
    let flyer = &shard.query_rows(&format!(
        "SELECT z,resting,player_flags FROM game_world_entity WHERE guid = {passenger}"
    ))[0];
    assert!((flyer["z"].parse::<f32>().unwrap() - 1000.0).abs() < 0.01);
    assert_eq!(flyer["resting"], "false");
    assert_eq!(flyer["player_flags"], "0");
}

/// Starts a 130 yard flight from a tavern: Elwynn, one terrain cell of `middle`, then Westfall.
fn fly_from_a_tavern(name: &str, middle: u32) -> (Standalone, ReducerConnection, u64) {
    let (shard, passenger, _) = fixture(name);
    shard.insert_row(
        "game_area_trigger",
        &[
            ("id", &5090902),
            ("x", &0),
            ("y", &0),
            ("z", &0),
            ("radius", &10),
        ],
    );
    shard.insert_row("game_tavern_area_trigger", &[("trigger_id", &5090902)]);
    shard.insert_rows(
        "game_area",
        &[
            &[
                ("id", &1519),
                ("area_bit", &1),
                ("flags", &256),
                ("faction_group", &2),
                ("name", &"Stormwind"),
            ],
            &[
                ("id", &12),
                ("area_bit", &2),
                ("faction_group", &2),
                ("name", &"Elwynn Forest"),
            ],
            &[
                ("id", &40),
                ("area_bit", &3),
                ("faction_group", &2),
                ("name", &"Westfall"),
            ],
        ],
    );
    let y_cell = lyracore_shared::terrain::cell_index(0.0).unwrap();
    let cells = [
        (0.0, 12),
        (16.0, 12),
        (50.0, middle),
        (83.0, 40),
        (116.0, 40),
    ]
    .map(|(x, area)| {
        let x_cell = lyracore_shared::terrain::cell_index(x).unwrap();
        taxi_route::terrain_cell(area, (x_cell, y_cell))
    })
    .join(",");
    shard.assert_call("debug_put_terrain_cells", &["0", &format!("[{cells}]")]);
    shard.assert_sql(&format!(
        "UPDATE game_character SET map_id = 0, x = 0, y = 0, z = 0, zone_id = 0 WHERE guid = {passenger}"
    ));
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    let connection = enter(&shard, passenger);
    assert_eq!(resting(&shard, passenger), ("true".into(), "32".into()));
    start_taxi_flight(&shard, passenger, 130);
    (shard, connection, passenger)
}

fn resting(shard: &Standalone, guid: u64) -> (String, String) {
    let row = shard.query_rows(&format!(
        "SELECT resting,player_flags FROM game_world_entity WHERE guid = {guid}"
    ))[0]
        .clone();
    (row["resting"].clone(), row["player_flags"].clone())
}

fn in_the_air(shard: &Standalone, passenger: u64) -> bool {
    !shard
        .query_rows(&format!(
            "SELECT character_guid FROM game_active_taxi_flight WHERE character_guid = {passenger}"
        ))
        .is_empty()
}

/// Flies 3.5 s at 32 yd/s, which ends over Westfall with the flight still active.
fn resting_over_westfall(shard: &Standalone, passenger: u64) -> (String, String) {
    shard.assert_call("debug_advance_roll_batch", &["70"]);
    assert!(in_the_air(shard, passenger));
    let flyer = &shard.query_rows(&format!(
        "SELECT zone_id FROM game_world_entity WHERE guid = {passenger}"
    ))[0];
    assert_eq!(flyer["zone_id"], "40");
    resting(shard, passenger)
}

fn resting_after_landing(shard: &Standalone, passenger: u64) -> (String, String) {
    shard.assert_call("debug_advance_roll_batch", &["40"]);
    assert!(!in_the_air(shard, passenger));
    resting(shard, passenger)
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_tavern_rest_lasts_through_a_flight_until_landing_checks_it_again() {
    let (shard, _connection, passenger) = fly_from_a_tavern("tavern-rest-flight", 12);

    assert_eq!(
        resting_over_westfall(&shard, passenger),
        ("true".into(), "32".into())
    );
    assert_eq!(
        resting_after_landing(&shard, passenger),
        ("false".into(), "0".into())
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_flight_over_a_capital_replaces_a_tavern_rest_with_a_city_rest() {
    let (shard, _connection, passenger) = fly_from_a_tavern("tavern-rest-capital", 1519);

    // The city rest ends with the city, and the tavern rest does not come back.
    assert_eq!(
        resting_over_westfall(&shard, passenger),
        ("false".into(), "0".into())
    );
    assert_eq!(
        resting_after_landing(&shard, passenger),
        ("false".into(), "0".into())
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn tavern_rest_uses_imported_trigger_geometry() {
    let (shard, character, _) = fixture("tavern-rest");
    shard.insert_row(
        "game_area_trigger",
        &[
            ("id", &5090902),
            ("x", &-9464),
            ("y", &42),
            ("z", &56),
            ("box_length", &8),
            ("box_width", &6),
            ("box_height", &4),
        ],
    );
    shard.insert_row("game_tavern_area_trigger", &[("trigger_id", &5090902)]);
    shard.assert_sql(&format!(
        "UPDATE game_character SET map_id = 0, x = -9459, y = 42, z = 56 WHERE guid = {character}"
    ));
    let _connection = enter(&shard, character);
    shard.assert_call(
        "debug_check_rest_at",
        &[&character.to_string(), "0", "-9464", "42"],
    );
    let rest = || {
        shard.query_rows(&format!(
            "SELECT resting,player_bytes_2 FROM game_world_entity WHERE guid = {character}"
        ))[0]
            .clone()
    };
    let state = rest();
    assert_eq!(state["resting"], "true");
    assert_eq!(state["player_bytes_2"].parse::<u32>().unwrap() >> 24, 2);
    shard.assert_call(
        "debug_check_rest_at",
        &[&character.to_string(), "0", "-9459", "42"],
    );
    let state = rest();
    assert_eq!(state["resting"], "false");
    assert_eq!(state["player_bytes_2"].parse::<u32>().unwrap() >> 24, 2);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn world_entry_resets_rest_state_before_bonus_threshold() {
    let (shard, character, _) = fixture("rest-state-login");
    shard.assert_sql(&format!(
        "UPDATE game_character SET rested_xp = 5, rest_state = 1 WHERE guid = {character}"
    ));
    let _connection = enter(&shard, character);
    let entity = &shard.query_rows(&format!(
        "SELECT player_bytes_2 FROM game_world_entity WHERE guid = {character}"
    ))[0];
    assert_eq!(entity["player_bytes_2"].parse::<u32>().unwrap() >> 24, 2);
    let saved = &shard.query_rows(&format!(
        "SELECT rest_state FROM game_character WHERE guid = {character}"
    ))[0];
    assert_eq!(saved["rest_state"], "2");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn neutral_capital_does_not_rest_on_ffa_pvp_realm() {
    let (shard, character, _) = fixture("ffa-capital-rest");
    shard.assert_sql("UPDATE game_realm SET realm_type = 16 WHERE id = 1");
    shard.insert_row(
        "game_area",
        &[
            ("id", &5090901),
            ("area_bit", &1),
            ("flags", &256),
            ("name", &"Neutral capital"),
        ],
    );
    let cell = lyracore_shared::terrain::cell_index(0.0).unwrap();
    shard.assert_call(
        "debug_put_terrain_cells",
        &[
            "0",
            &format!("[{}]", taxi_route::terrain_cell(5090901, (cell, cell))),
        ],
    );
    let _connection = enter(&shard, character);
    shard.assert_call(
        "debug_check_rest_at",
        &[&character.to_string(), "0", "0", "0"],
    );
    let row = &shard.query_rows(&format!(
        "SELECT resting,player_flags FROM game_world_entity WHERE guid = {character}"
    ))[0];
    assert_eq!(row["resting"], "false");
    assert_eq!(
        row["player_flags"],
        lyracore_shared::constants::player_flags::FFA_PVP.to_string()
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_zone_update_settles_the_character_in_the_zone_at_its_position() {
    let (shard, character, _) = fixture("zone-update");
    shard.insert_row(
        "game_area",
        &[
            ("id", &5090901),
            ("area_bit", &1),
            ("name", &"Zone update fixture"),
        ],
    );
    let cell = lyracore_shared::terrain::cell_index(0.0).unwrap();
    shard.assert_call(
        "debug_put_terrain_cells",
        &[
            "0",
            &format!("[{}]", taxi_route::terrain_cell(5090901, (cell, cell))),
        ],
    );
    shard.assert_sql(&format!(
        "UPDATE game_character SET map_id = 0, x = 0, y = 0, z = 0 WHERE guid = {character}"
    ));
    let mut connection = enter(&shard, character);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET zone_id = 0 WHERE guid = {character}"
    ));

    // The client names zone 7; vmangos takes the zone at the Character's position.
    connection
        .call(
            "native_world_receive",
            json!([0x1f4u32, 7u32.to_le_bytes()]),
        )
        .unwrap();

    let entity = &shard.query_rows(&format!(
        "SELECT zone_id FROM game_world_entity WHERE guid = {character}"
    ))[0];
    assert_eq!(entity["zone_id"], "5090901");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_submitted_gm_survey_is_stored_with_the_first_answer_to_each_question() {
    let (shard, character, _) = fixture("gm-survey");
    let mut connection = enter(&shard, character);

    let mut body = 7u32.to_le_bytes().to_vec();
    for (question, rank) in [(3u32, 4u8), (3, 1)] {
        body.extend_from_slice(&question.to_le_bytes());
        body.push(rank);
        body.extend_from_slice(b"quick\0");
    }
    body.extend_from_slice(&0u32.to_le_bytes());
    body.extend_from_slice(b"thanks\0");
    connection
        .call("native_world_receive", json!([0x32au32, body]))
        .unwrap();

    let surveys = shard.query_rows("SELECT character_guid,main_survey,comment FROM game_gm_survey");
    assert_eq!(surveys.len(), 1);
    assert_eq!(surveys[0]["character_guid"], character.to_string());
    assert_eq!(surveys[0]["main_survey"], "7");
    assert_eq!(surveys[0]["comment"], "thanks");
}

fn start_taxi_flight(shard: &Standalone, passenger: u64, destination_x: u32) {
    start_taxi_flight_on_route(
        shard,
        passenger,
        &[(0.0, 0.0, 0.0), (destination_x as f32, 0.0, 0.0)],
    );
}

fn start_taxi_flight_on_route(shard: &Standalone, passenger: u64, route: &[(f32, f32, f32)]) {
    let &(start_x, start_y, start_z) = route.first().expect("taxi route has a start");
    let &(end_x, end_y, end_z) = route.last().expect("taxi route has an end");
    shard.insert_rows(
        "game_taxi_node",
        &[
            &[
                ("id", &5090990),
                ("client_node_id", &100),
                ("x", &start_x),
                ("y", &start_y),
                ("z", &start_z),
                ("name", &"Start"),
                ("mount_display_alliance", &1147),
            ],
            &[
                ("id", &5090991),
                ("client_node_id", &101),
                ("x", &end_x),
                ("y", &end_y),
                ("z", &end_z),
                ("name", &"End"),
                ("mount_display_alliance", &1147),
            ],
        ],
    );
    shard.insert_row(
        "game_taxi_path",
        &[
            ("id", &5090992),
            ("source_node_id", &5090990),
            ("destination_node_id", &5090991),
        ],
    );
    let ids: Vec<_> = (0..route.len())
        .map(|index| (5090993 + index, index))
        .collect();
    let mut nodes: Vec<[Field; 6]> = Vec::new();
    for ((id, index), (x, y, z)) in ids.iter().zip(route) {
        nodes.push([
            ("id", id),
            ("path_id", &5090992),
            ("node_index", index),
            ("x", x),
            ("y", y),
            ("z", z),
        ]);
    }
    let nodes: Vec<&[Field]> = nodes.iter().map(|node| &node[..]).collect();
    shard.insert_rows("game_taxi_path_node", &nodes);
    shard.insert_row(
        "game_active_taxi_flight",
        &[
            ("character_guid", &passenger),
            ("path_id", &5090992),
            ("source_node_id", &5090990),
            ("destination_node_id", &5090991),
            ("mount_display_id", &1147),
        ],
    );
    shard.assert_call(
        "gw_arm_taxi_flight",
        &[&format!("{{\"guid\":{passenger},\"ownership\":null}}")],
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_reconnecting_passenger_applies_class_specific_starting_passives() {
    use lyracore_shared::spell::taxonomy::{A_MOD_STAT_PCT, SPELL_ATTR_PASSIVE, STAT_SPI};

    let (shard, passenger, _) = fixture("taxi-reconnect-passives");
    shard.assert_sql(&format!(
        "UPDATE game_character SET x = 0, y = 0, z = 0 WHERE guid = {passenger}"
    ));
    shard.assert_sql("DELETE FROM game_level_stats WHERE race = 1 AND class = 1 AND level = 1");
    shard.insert_row(
        "game_level_stats",
        &[
            ("race_class_level", &65793),
            ("race", &1),
            ("class", &1),
            ("level", &1),
            ("strength", &23),
            ("agility", &20),
            ("stamina", &22),
            ("intellect", &20),
            ("spirit", &20),
        ],
    );
    shard.assert_sql("DELETE FROM game_createinfo_spell WHERE spell_id = 20598");
    shard.insert_row(
        "game_createinfo_spell",
        &[
            ("id", &5090908),
            ("race", &1),
            ("class", &1),
            ("spell_id", &20598),
        ],
    );
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &20598),
            ("name", &"Spirit passive fixture"),
            ("school_mask", &1),
            ("max_stacks", &1),
            ("attributes", &SPELL_ATTR_PASSIVE),
            ("spell_level", &1),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &82392),
            ("spell_id", &20598),
            ("kind", &A_MOD_STAT_PCT),
            ("base_points", &5),
            ("p_0", &STAT_SPI),
        ],
    );
    let spirit = || {
        shard.query_rows(&format!(
            "SELECT spirit FROM game_world_entity WHERE guid = {passenger}"
        ))[0]["spirit"]
            .clone()
    };
    let first = enter(&shard, passenger);
    assert_eq!(
        spirit(),
        "21",
        "starting passives must apply before login CREATE"
    );
    start_taxi_flight_on_route(
        &shard,
        passenger,
        &[(0.0, 0.0, 0.0), (1000.0, 0.0, 0.0), (2000.0, 0.0, 0.0)],
    );
    drop(first);
    assert!(lyracore_test_support::poll_until(
        Duration::from_secs(5),
        || shard
            .query_rows("SELECT * FROM game_native_player")
            .is_empty()
    ));
    let _second = enter(&shard, passenger);
    assert_eq!(
        spirit(),
        "21",
        "reconnect must retain the five-percent Spirit bonus"
    );
    assert_eq!(
        shard
            .query_rows(&format!(
                "SELECT id FROM game_aura WHERE target_guid = {passenger} AND spell_id = 20598"
            ))
            .len(),
        1
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_reconnecting_passenger_keeps_both_taxi_flags() {
    use lyracore_shared::constants::unit_flags;

    let (shard, passenger, _) = fixture("taxi-reconnect");
    let first = enter(&shard, passenger);
    start_taxi_flight_on_route(
        &shard,
        passenger,
        &[(0.0, 0.0, 0.0), (1000.0, 0.0, 0.0), (2000.0, 0.0, 0.0)],
    );
    let flags = |shard: &Standalone| -> u32 {
        shard.query_rows(&format!(
            "SELECT unit_flags FROM game_world_entity WHERE guid = {passenger}"
        ))[0]["unit_flags"]
            .parse()
            .unwrap()
    };
    let taxi_flags = unit_flags::TAXI_FLIGHT | unit_flags::REMOVE_CLIENT_CONTROL;
    assert_eq!(flags(&shard) & taxi_flags, taxi_flags);
    drop(first);
    assert!(lyracore_test_support::poll_until(
        Duration::from_secs(5),
        || shard
            .query_rows("SELECT * FROM game_native_player")
            .is_empty()
    ));
    assert_eq!(
        shard
            .query_rows(&format!(
                "SELECT * FROM game_active_taxi_flight WHERE character_guid = {passenger}"
            ))
            .len(),
        1
    );
    let _second = enter(&shard, passenger);
    assert_eq!(flags(&shard) & taxi_flags, taxi_flags);
}

fn decoded_taxi_entry_packets(packets: &[NativePacket]) -> Vec<wire_client::decode::Packet> {
    packets
        .iter()
        .filter_map(|packet| {
            let opcode = packet.opcode?;
            if ![0x00a9, 0x00dd, 0x0143, 0x0144, 0x016e].contains(&opcode) {
                return None;
            }
            Some(wire_client::decode::decode(opcode, &packet.body).unwrap())
        })
        .collect()
}

fn assert_taxi_resumes_after_world_entry(packets: &[wire_client::decode::Packet], passenger: u64) {
    use lyracore_shared::constants::unit_flags;
    use wire_client::decode::Field;

    let flags: Vec<_> = packets
        .iter()
        .flat_map(|packet| match packet.fields.get("objects") {
            Some(Field::List(objects)) => objects.iter(),
            _ => [].iter(),
        })
        .filter_map(|object| {
            let Field::Object(object) = object else {
                return None;
            };
            if object.get("guid") != Some(&Field::Guid(passenger)) {
                return None;
            }
            let Some(Field::Object(values)) = object.get("values") else {
                return None;
            };
            let Some(Field::Unsigned(flags)) = values.get("field_46") else {
                return None;
            };
            Some((object.get("kind").cloned().unwrap(), *flags as u32))
        })
        .collect();
    let controlled = unit_flags::PLAYER_CONTROLLED;
    let flying = controlled | unit_flags::TAXI_FLIGHT | unit_flags::REMOVE_CLIENT_CONTROL;
    assert_eq!(
        flags,
        vec![
            (Field::Unsigned(2), controlled | unit_flags::IN_COMBAT),
            (Field::Unsigned(0), flying | unit_flags::IN_COMBAT)
        ]
    );
    let sequence: Vec<_> = packets
        .iter()
        .filter(|packet| [0x0143, 0x0144, 0x016e, 0x00dd].contains(&packet.opcode))
        .map(|packet| packet.opcode)
        .collect();
    assert_eq!(sequence, vec![0x0144, 0x016e, 0x00dd]);
    let resumed_spline = packets
        .iter()
        .find(|packet| packet.opcode == 0x00dd)
        .unwrap();
    let Some(Field::List(points)) = resumed_spline.fields.get("points") else {
        panic!("resumed spline has no point list");
    };
    assert_eq!(points.len(), 1, "the selected resume node is replaced");
    assert!(packets.iter().any(|packet| packet.opcode == 0x0144
        && packet.fields.get("victim") == Some(&Field::Guid(passenger))));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_reconnecting_passenger_enters_the_world_before_resuming_taxi() {
    use lyracore_shared::constants::unit_flags;

    let (shard, passenger, _) = fixture("taxi-entry-order");
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    shard.assert_sql("DELETE FROM game_faction_template WHERE id = 1 OR id = 14");
    shard.insert_rows(
        "game_faction_template",
        &[
            &[
                ("id", &1),
                ("faction", &1),
                ("faction_group", &3),
                ("friend_group", &2),
                ("enemy_group", &12),
            ],
            &[
                ("id", &14),
                ("faction", &14),
                ("faction_group", &8),
                ("enemy_group", &1),
            ],
        ],
    );
    shard.assert_sql(&format!(
        "UPDATE game_character SET x = 0, y = 0, z = 0 WHERE guid = {passenger}"
    ));
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    let first = enter(&shard, passenger);
    start_taxi_flight_on_route(
        &shard,
        passenger,
        &[(0.0, 0.0, 0.0), (1000.0, 0.0, 0.0), (2000.0, 0.0, 0.0)],
    );
    for _ in 0..20 {
        shard.assert_call("debug_advance_virtual_clock", &["50000"]);
    }
    shard.assert_call(
        "debug_spawn_at_feet",
        &[&passenger.to_string(), &TEST_WOLF_ENTRY.to_string(), "2"],
    );
    drop(first);
    assert!(lyracore_test_support::poll_until(
        Duration::from_secs(5),
        || shard
            .query_rows("SELECT * FROM game_native_player")
            .is_empty()
    ));
    let mut second = enter(&shard, passenger);
    let packets = decoded_taxi_entry_packets(&second.drain_packets());
    assert_taxi_resumes_after_world_entry(&packets, passenger);
    for _ in 0..24 {
        shard.assert_call("debug_advance_virtual_clock", &["50000"]);
    }
    let entity = &shard.query_rows(&format!(
        "SELECT unit_flags FROM game_world_entity WHERE guid = {passenger}"
    ))[0];
    let flying =
        unit_flags::PLAYER_CONTROLLED | unit_flags::TAXI_FLIGHT | unit_flags::REMOVE_CLIENT_CONTROL;
    assert_eq!(entity["unit_flags"].parse::<u32>().unwrap(), flying);
    assert!(shard
        .query_rows(&format!(
            "SELECT attacker_guid FROM game_melee_attack WHERE target_guid = {passenger}"
        ))
        .is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_reconnect_on_the_last_taxi_segment_lands_on_the_next_tick() {
    let (shard, passenger, _) = fixture("taxi-last-segment-reconnect");
    // Persist the departing rider before editing the saved position. The default
    // disconnect grace would leave the live rider at the beginning of the route.
    shard.assert_call(
        "native_set_world_settings",
        &[r#""Welcome to LyraCore.""#, "false", "1", "false"],
    );
    shard.assert_sql(&format!(
        "UPDATE game_character SET x = 0, y = 0, z = 0 WHERE guid = {passenger}"
    ));
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    let first = enter(&shard, passenger);
    start_taxi_flight_on_route(
        &shard,
        passenger,
        &[(0.0, 0.0, 0.0), (1000.0, 0.0, 0.0), (2000.0, 0.0, 0.0)],
    );
    drop(first);
    assert!(lyracore_test_support::poll_until(
        Duration::from_secs(5),
        || shard
            .query_rows("SELECT * FROM game_native_player")
            .is_empty()
    ));
    shard.assert_sql(&format!(
        "UPDATE game_character SET x = 1500, orientation = 0.5 WHERE guid = {passenger}"
    ));
    let mut second = enter(&shard, passenger);
    let packets = decoded_taxi_entry_packets(&second.drain_packets());
    assert!(packets.iter().any(|packet| packet.opcode == 0x016e));
    assert!(!packets.iter().any(|packet| packet.opcode == 0x00dd));
    let movement = &shard.query_rows(&format!(
        "SELECT movement_flags FROM game_world_entity WHERE guid = {passenger}"
    ))[0];
    assert_eq!(movement["movement_flags"], "0");
    for _ in 0..2 {
        shard.assert_call("debug_advance_virtual_clock", &["50000"]);
    }
    let entity = &shard.query_rows(&format!(
        "SELECT x, orientation, mount_display_id FROM game_world_entity WHERE guid = {passenger}"
    ))[0];
    assert_eq!(entity["x"].parse::<f32>().unwrap(), 2000.0);
    assert_eq!(entity["orientation"].parse::<f32>().unwrap(), 0.5);
    assert_eq!(entity["mount_display_id"], "0");
    assert!(shard
        .query_rows(&format!(
            "SELECT * FROM game_active_taxi_flight WHERE character_guid = {passenger}"
        ))
        .is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_taxi_passenger_can_share_a_quest_with_a_nearby_member() {
    use lyracore_shared::quest::QUEST_FLAG_SHARABLE;

    const QUEST: u32 = 5_096_200;
    const MEMBER: u64 = 5_096_201;
    let (shard, guid, _) = fixture("taxi-quest-share");
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    let mut connection = enter(&shard, guid);
    let position = &shard.query_rows(&format!(
        "SELECT map_id, x, y, z FROM game_world_entity WHERE guid = {guid}"
    ))[0];
    shard.assert_call(
        "debug_stage_meeting_stone_character",
        &[
            &MEMBER.to_string(),
            &MEMBER.to_string(),
            "1",
            "1",
            "18",
            &position["map_id"],
            &position["x"],
            &position["y"],
            &position["z"],
        ],
    );
    shard.assert_call(
        "debug_stage_meeting_stone_group",
        &[&guid.to_string(), &json!([MEMBER]).to_string(), "false"],
    );
    shard.insert_row(
        "game_quest_template",
        &[
            ("entry", &QUEST),
            ("quest_level", &18),
            ("title", &"Shared quest"),
            ("zone_or_sort", &12),
        ],
    );
    shard.insert_row(
        "game_quest_flags",
        &[("quest_entry", &QUEST), ("flags", &QUEST_FLAG_SHARABLE)],
    );
    shard.assert_call(
        "debug_grant_quest",
        &[&guid.to_string(), &QUEST.to_string()],
    );
    shard.insert_row(
        "game_active_taxi_flight",
        &[
            ("character_guid", &guid),
            ("path_id", &5090102),
            ("source_node_id", &5090100),
            ("destination_node_id", &5090101),
            ("mount_display_id", &1147),
            ("fare", &25),
            ("started_micros", &1_800_000_000_000_000u64),
        ],
    );
    connection
        .call(
            "native_world_receive",
            json!([0x019du32, QUEST.to_le_bytes()]),
        )
        .unwrap();
    let offers = shard.query_rows(&format!(
        "SELECT sharer_guid, quest_entry FROM game_quest_share WHERE receiver_guid = {MEMBER}"
    ));
    assert_eq!(offers.len(), 1);
    assert_eq!(offers[0]["sharer_guid"], guid.to_string());
    assert_eq!(offers[0]["quest_entry"], QUEST.to_string());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn cancelling_stealth_clears_both_visibility_flags_and_the_vanish_buff() {
    use lyracore_shared::spell::taxonomy::{A_FLAG, A_STEALTH, SPELL_FAMILY_ROGUE, T_SELF};
    let (shard, guid, mut own) = relay_fixture("stealth-fields");
    for (spell, kind, name, flags) in [
        (11327u32, A_FLAG, "Vanish", 0x800u64),
        (1787, A_STEALTH, "Stealth", 0x0040_0000),
    ] {
        shard.insert_row(
            "game_spell",
            &[
                ("spell_id", &spell),
                ("name", &name),
                ("family_name", &SPELL_FAMILY_ROGUE),
                ("family_flags", &flags),
                ("duration_ms", &10000),
                ("gcd_ms", &0),
                ("attributes_ex", &0x20u32),
            ],
        );
        shard.insert_row(
            "game_spell_effect",
            &[
                ("id", &(u64::from(spell) * 4)),
                ("spell_id", &spell),
                ("kind", &kind),
                ("p_1", &if kind == A_FLAG { 16 } else { 0 }),
                ("target", &T_SELF),
            ],
        );
    }
    let applied = fields(force_cast(&mut own, guid, 11327), guid);
    force_cast(&mut own, guid, 1787);
    assert_ne!(applied[&138] & 0x0200_0000, 0);
    assert_ne!(applied[&1260] & 0x2000, 0);
    let vanish = || {
        shard.query_rows(&format!(
            "SELECT id FROM game_aura WHERE target_guid = {guid} AND spell_id = 11327"
        ))
    };
    assert_eq!(vanish().len(), 1);
    let cleared = fields(
        relay_call(
            &mut own,
            "native_world_receive",
            json!([0x0136, 1787u32.to_le_bytes()]),
        ),
        guid,
    );
    assert_eq!(cleared[&138] & 0x0200_0000, 0);
    assert_eq!(cleared[&1260], applied[&1260] & !0x2000);
    assert!(vanish().is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn retribution_replaces_devotion_in_the_same_slot_and_removes_its_armor() {
    use lyracore_shared::spell::taxonomy::{
        A_DAMAGE_SHIELD, A_MOD_RESISTANCE, CAST_FLAG_AREA_AURA, P_SCHOOL_MASK, RESIST_ARMOR, T_SELF,
    };
    let (shard, subject, mut own) = relay_fixture("paladin-aura-replacement");
    for (id, name, kind, points) in [
        (465u32, "Devotion Aura", A_MOD_RESISTANCE, 55),
        (10300, "Retribution Aura", A_DAMAGE_SHIELD, 16),
    ] {
        shard.insert_row(
            "game_spell",
            &[
                ("spell_id", &id),
                ("name", &name),
                ("family_name", &10),
                ("cast_flags", &CAST_FLAG_AREA_AURA),
                ("duration_ms", &600_000),
                ("gcd_ms", &0),
            ],
        );
        shard.insert_row(
            "game_spell_effect",
            &[
                ("id", &(u64::from(id) * 4)),
                ("spell_id", &id),
                ("kind", &kind),
                ("target", &T_SELF),
                ("base_points", &points),
                ("radius_yd", &30.0),
                ("p_0", &RESIST_ARMOR),
                ("p_0_kind", &P_SCHOOL_MASK),
            ],
        );
    }
    let devotion = fields(force_cast(&mut own, subject, 465), subject);
    assert_eq!(devotion[&47], 465);
    let retribution = fields(force_cast(&mut own, subject, 10300), subject);
    assert_eq!(retribution[&47], 10300);
    assert_eq!(retribution[&155] + 55, devotion[&155]);
    assert!(shard
        .query_rows(&format!(
            "SELECT slot FROM game_aura WHERE target_guid = {subject} AND spell_id = 465"
        ))
        .is_empty());
}
