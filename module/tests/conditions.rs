mod support;

use lyracore_package_delta::fixture_ids::{
    FIXTURE_BLADE, FIXTURE_JERKY, SCENARIO_QUEST, SCENARIO_QUESTGIVER_ENTRY, SCENARIO_VENDOR_ENTRY,
    TEST_WOLF_ENTRY,
};
use lyracore_shared::condition::ConditionKind;
use support::Standalone;

const CHARACTER: u64 = 1;
/// Holds while the Character carries `FIXTURE_BLADE`.
const CARRIES_BLADE: u32 = 931_001;

fn realm(name: &str) -> Standalone {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    shard.assert_call("debug_spawn_player_entity", &[&CHARACTER.to_string()]);
    shard.insert_row(
        "game_gossip_condition",
        &[
            ("condition_id", &CARRIES_BLADE),
            ("kind", &ConditionKind::Item.code()),
            ("value_1", &FIXTURE_BLADE),
            ("value_2", &1u32),
            ("value_3", &0u32),
            ("value_4", &0u32),
            ("flags", &0u8),
        ],
    );
    shard
}

fn grant_blade(shard: &Standalone, character: u64) {
    shard.assert_call(
        "debug_grant_item",
        &[&character.to_string(), &FIXTURE_BLADE.to_string(), "1"],
    );
}

/// The newest creature of `entry`, spawned beside the Character.
fn spawn_beside(shard: &Standalone, entry: u32) -> u64 {
    shard.assert_call(
        "debug_spawn_at_feet",
        &[&CHARACTER.to_string(), &entry.to_string(), "2.0"],
    );
    shard
        .query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE entry = {entry}"
        ))
        .iter()
        .map(|row| support::number::<u64>(row, "guid"))
        .max()
        .expect("the spawned creature must exist")
}

fn outcome(shard: &Standalone, reducer: &str, args: &[&str]) -> Result<(), String> {
    let output = shard.call(reducer, args);
    if output.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).into_owned())
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_vendor_offer_is_sold_only_to_a_character_its_condition_holds_for() {
    let shard = realm("condition-vendor");
    let vendor = spawn_beside(&shard, SCENARIO_VENDOR_ENTRY);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET money = 50000 WHERE guid = {CHARACTER}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_npc_vendor SET condition_id = {CARRIES_BLADE} \
         WHERE creature_entry = {SCENARIO_VENDOR_ENTRY} AND item_entry = {FIXTURE_JERKY}"
    ));
    let buy = || {
        outcome(
            &shard,
            "debug_buy_item",
            &[
                &CHARACTER.to_string(),
                &vendor.to_string(),
                &FIXTURE_JERKY.to_string(),
                "1",
            ],
        )
    };

    let refused = buy().expect_err("the offer is hidden from a Character without the blade");
    assert!(
        refused.contains("vendor does not sell that item"),
        "{refused}"
    );
    grant_blade(&shard, CHARACTER);
    buy().expect("the condition now holds");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_quest_is_accepted_only_by_a_character_its_condition_holds_for() {
    let shard = realm("condition-quest");
    let giver = spawn_beside(&shard, SCENARIO_QUESTGIVER_ENTRY);
    shard.assert_sql(&format!(
        "UPDATE game_quest_template SET condition_id = {CARRIES_BLADE} WHERE entry = {SCENARIO_QUEST}"
    ));
    let accept = || {
        outcome(
            &shard,
            "debug_accept_quest",
            &[
                &CHARACTER.to_string(),
                &giver.to_string(),
                &SCENARIO_QUEST.to_string(),
            ],
        )
    };
    let taken = || {
        shard
            .query_rows(&format!(
                "SELECT quest_entry FROM game_character_quest \
                 WHERE character_guid = {CHARACTER} AND quest_entry = {SCENARIO_QUEST}"
            ))
            .len()
    };

    accept().expect_err("the condition fails without the blade");
    assert_eq!(taken(), 0);
    grant_blade(&shard, CHARACTER);
    accept().expect("the condition now holds");
    assert_eq!(taken(), 1);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_area_trigger_teleports_only_a_character_its_condition_holds_for() {
    const DUNGEON_MAP: u32 = 931_002;
    const TRIGGER: u32 = 931_003;
    let shard = realm("condition-areatrigger");
    shard.insert_row(
        "game_map",
        &[
            ("id", &DUNGEON_MAP),
            ("internal_name", &"Fixture"),
            ("name", &"Fixture"),
            ("map_type", &1u8),
        ],
    );
    shard.insert_row(
        "game_area_trigger",
        &[
            ("id", &TRIGGER),
            ("map_id", &0u32),
            ("x", &0.0f32),
            ("y", &0.0f32),
            ("z", &0.0f32),
            ("radius", &5.0f32),
        ],
    );
    shard.insert_row(
        "game_areatrigger_teleport",
        &[
            ("trigger_id", &TRIGGER),
            ("target_map", &DUNGEON_MAP),
            ("x", &10.0f32),
            ("y", &20.0f32),
            ("z", &30.0f32),
            ("o", &0.0f32),
            ("name", &"Fixture entrance"),
            ("condition_id", &CARRIES_BLADE),
        ],
    );
    let map = || {
        shard.query_rows(&format!(
            "SELECT map_id FROM game_character WHERE guid = {CHARACTER}"
        ))[0]["map_id"]
            .clone()
    };
    let home = map();
    let enter = || {
        shard.assert_call(
            "debug_enter_areatrigger",
            &[&CHARACTER.to_string(), &TRIGGER.to_string()],
        )
    };

    enter();
    assert_eq!(map(), home, "the condition fails without the blade");
    grant_blade(&shard, CHARACTER);
    enter();
    assert_eq!(map(), DUNGEON_MAP.to_string());
}

const PARTY: u64 = 931_010;

fn provision_second(shard: &Standalone) -> u64 {
    let credentials = serde_json::to_string(&vec![0u8; 32]).unwrap();
    shard.assert_call(
        "provision_account",
        &["\"SECOND\"", &credentials, &credentials],
    );
    let account =
        shard.query_rows("SELECT id FROM game_account WHERE username = 'SECOND'")[0]["id"].clone();
    shard.assert_call(
        "create_character",
        &[
            &account,
            "\"Second\"",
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
    let second: u64 = shard.query_rows("SELECT guid FROM game_character WHERE name = 'Second'")[0]
        ["guid"]
        .parse()
        .unwrap();
    shard.assert_call("debug_spawn_player_entity", &[&second.to_string()]);
    second
}

/// Kills a wolf that drops one jerky under `CARRIES_BLADE`, tagged by a party of the Character and
/// a second Character, each carrying the blade as `carries` says, and returns the second
/// Character and the jerky rows as `(reserved_for, condition_id)`.
fn party_jerky(name: &str, carries: [bool; 2]) -> (u64, Vec<(u64, u32)>) {
    let shard = realm(name);
    let second = provision_second(&shard);
    let wolf = spawn_beside(&shard, TEST_WOLF_ENTRY);
    for (member, carries) in [CHARACTER, second].into_iter().zip(carries) {
        if carries {
            grant_blade(&shard, member);
        }
    }
    shard.assert_sql(&format!(
        "DELETE FROM game_creature_loot WHERE creature_entry = {TEST_WOLF_ENTRY}"
    ));
    shard.insert_row(
        "game_creature_loot",
        &[
            ("id", &931_020u64),
            ("creature_entry", &TEST_WOLF_ENTRY),
            ("item_entry", &FIXTURE_JERKY),
            ("chance_bp", &10_000u32),
            ("count", &1u32),
            ("condition_id", &CARRIES_BLADE),
        ],
    );
    shard.insert_row(
        "game_group",
        &[
            ("group_id", &PARTY),
            ("leader_guid", &CHARACTER),
            ("loot_method", &0u8),
        ],
    );
    let no_identity = format!("0x{}", "00".repeat(32));
    for (id, member) in [(931_011u64, CHARACTER), (931_012, second)] {
        shard.insert_row(
            "game_group_member",
            &[
                ("id", &id),
                ("group_id", &PARTY),
                ("character_guid", &member),
                ("owner_identity", &no_identity),
            ],
        );
        shard.insert_row(
            "game_creature_quest_tap_member",
            &[
                ("id", &id),
                ("creature_guid", &wolf),
                ("character_guid", &member),
            ],
        );
    }
    shard.insert_row(
        "game_creature_quest_tap",
        &[("creature_guid", &wolf), ("character_guid", &CHARACTER)],
    );
    shard.insert_row(
        "game_creature_loot_tag_group",
        &[("creature_guid", &wolf), ("group_id", &PARTY)],
    );
    shard.assert_call(
        "debug_kill_creature",
        &[&CHARACTER.to_string(), &wolf.to_string()],
    );
    let mut rows: Vec<(u64, u32)> = shard
        .query_rows(&format!(
            "SELECT reserved_for, condition_id FROM game_corpse_loot \
             WHERE corpse_guid = {wolf} AND item_entry = {FIXTURE_JERKY}"
        ))
        .iter()
        .map(|row| {
            (
                support::number(row, "reserved_for"),
                support::number(row, "condition_id"),
            )
        })
        .collect();
    rows.sort_unstable();
    (second, rows)
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_conditional_drop_is_reserved_for_the_one_party_member_it_holds_for() {
    let (_, rows) = party_jerky("condition-loot-first", [true, false]);
    assert_eq!(rows, [(CHARACTER, 0)]);
    let (second, rows) = party_jerky("condition-loot-second", [false, true]);
    assert_eq!(rows, [(second, 0)]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_conditional_drop_is_shared_when_it_holds_for_every_party_member_and_absent_when_for_none() {
    let (_, rows) = party_jerky("condition-loot-all", [true, true]);
    assert_eq!(rows, [(0, 0)]);
    let (_, rows) = party_jerky("condition-loot-none", [false, false]);
    assert!(rows.is_empty(), "{rows:?}");
}
