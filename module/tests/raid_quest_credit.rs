mod support;

use lyracore_package_delta::fixture_ids::TEST_WOLF_ENTRY;
use lyracore_shared::quest::QUEST_FLAG_RAID;
use support::Standalone;

const FLAGGED_QUEST: u32 = 5_097_100;
const PLAIN_QUEST: u32 = FLAGGED_QUEST + 1;

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn raid_quest_credit_keeps_the_raid_gate_and_party_parity() {
    let mut standalone = Standalone::start("raid-quest-credit");
    standalone.publish_module();
    for (reducer, args) in [
        ("claim_operator", &[][..]),
        ("install_guid_range", &["0"][..]),
        ("debug_spawn_player_entity", &["1"][..]),
        ("debug_verify_raid_quest_credit_fixture", &[][..]),
    ] {
        standalone.assert_call(reducer, args);
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_raid_member_takes_kill_credit_on_a_quest_with_the_raid_flag() {
    let mut shard = Standalone::start("raid-flag-kill-credit");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    shard.assert_call("debug_stage_meeting_stone_group", &["1", "[]", "true"]);
    for (quest, flags) in [(FLAGGED_QUEST, QUEST_FLAG_RAID), (PLAIN_QUEST, 0)] {
        shard.insert_row(
            "game_quest_template",
            &[
                ("entry", &quest),
                ("quest_level", &1),
                ("title", &"Raid credit"),
                ("zone_or_sort", &12),
            ],
        );
        shard.insert_row(
            "game_quest_flags",
            &[("quest_entry", &quest), ("flags", &flags)],
        );
        shard.insert_row(
            "game_quest_objective",
            &[
                ("id", &u64::from(quest)),
                ("quest_entry", &quest),
                ("obj_index", &0),
                ("kind", &0),
                ("target_entry", &TEST_WOLF_ENTRY),
                ("required_count", &2),
            ],
        );
        shard.assert_call("debug_grant_quest", &["1", &quest.to_string()]);
    }
    shard.assert_call(
        "debug_spawn_at_feet",
        &["1", &TEST_WOLF_ENTRY.to_string(), "3.0"],
    );
    let wolf = shard
        .query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY}"
        ))
        .iter()
        .map(|row| row["guid"].parse::<u64>().unwrap())
        .max()
        .unwrap()
        .to_string();
    // A death credits only the Characters that tapped the creature.
    shard.assert_call("debug_apply_damage", &[&wolf, "1", "1"]);

    shard.assert_call("debug_kill_creature", &["1", &wolf]);

    let count = |quest: u32| {
        shard.query_rows(&format!(
            "SELECT counts FROM game_character_quest WHERE quest_entry = {quest}"
        ))[0]["counts"]
            .clone()
    };
    assert_eq!(count(FLAGGED_QUEST), "1");
    assert_eq!(count(PLAIN_QUEST), "0");
}
