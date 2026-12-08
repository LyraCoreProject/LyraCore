mod support;

use lyracore_package_delta::fixture_ids::TEST_WOLF_ENTRY;
use support::{number, Standalone};

const KILL_QUEST: u32 = 5_093_870;
const GROUP: u64 = 5_093_871;
const HUMAN: &str = "1";
// vmangos Player::IsAtGroupRewardDistance reaches 74 yards.
const OUT_OF_REWARD_RANGE: f32 = 500.0;

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn loot_tag_owns_threat_lifetime_rewards_and_corpse_eligibility() {
    let mut standalone = Standalone::start("loot-tag");
    standalone.publish_module_anonymous();
    standalone.assert_call("claim_operator", &[]);
    standalone.assert_call("install_guid_range", &["0"]);
    standalone.assert_call_anonymous("debug_verify_loot_tag_fixture", &[]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_lone_tagger_gets_quest_credit_dead_and_out_of_reward_range() {
    let (shard, account) = realm("loot-tag-lone-quest");
    let tagger = character(&shard, &account, "Tagger");
    spawn(&shard, tagger);
    kill_quest(&shard, tagger);
    tagged_wolf(&shard, tagger);
    let (_, x, _, _) = position(&shard, tagger);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET x = {}, dead = true WHERE guid = {tagger}",
        x + OUT_OF_REWARD_RANGE
    ));

    kill_wolf(&shard, tagger);

    assert_eq!(
        kills(&shard, tagger),
        "1",
        "vmangos RewardSinglePlayerAtKill credits the tagger wherever it is"
    );
    assert_eq!(xp(&shard, tagger), 0, "vmangos GiveXP pays only the living");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_lone_tagger_out_of_reward_range_gets_experience_while_alive() {
    let (shard, account) = realm("loot-tag-lone-xp");
    let tagger = character(&shard, &account, "Tagger");
    spawn(&shard, tagger);
    tagged_wolf(&shard, tagger);
    let (_, x, _, _) = position(&shard, tagger);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET x = {} WHERE guid = {tagger}",
        x + OUT_OF_REWARD_RANGE
    ));

    kill_wolf(&shard, tagger);

    assert!(
        xp(&shard, tagger) > 0,
        "vmangos RewardSinglePlayerAtKill gives a living tagger the experience at any distance"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_group_its_tagger_joins_after_a_lone_tag_shares_the_kill() {
    let (shard, account) = realm("loot-tag-joined-group");
    let tagger = character(&shard, &account, "Tagger");
    let friend = character(&shard, &account, "Friend");
    spawn(&shard, tagger);
    spawn_beside(&shard, friend, tagger, 3.0);
    kill_quest(&shard, friend);
    let wolf = tagged_wolf(&shard, tagger);
    group(&shard, &[tagger, friend]);

    kill_wolf(&shard, tagger);

    assert_eq!(
        kills(&shard, friend),
        "1",
        "vmangos Unit::Kill pays the tagger's Group at the death"
    );
    assert!(
        xp(&shard, friend) > 0,
        "the late Group shares the experience"
    );
    let mut eligible: Vec<u64> = shard
        .query_rows(&format!(
            "SELECT eligible_guid FROM game_corpse_loot_eligible WHERE corpse_guid = {wolf}"
        ))
        .iter()
        .map(|row| number(row, "eligible_guid"))
        .collect();
    eligible.sort_unstable();
    let mut expected = vec![tagger, friend];
    expected.sort_unstable();
    assert_eq!(eligible, expected, "both may loot the corpse");
    let kill_group = shard.query_rows(&format!(
        "SELECT group_id, looter_guid FROM game_corpse_kill_group WHERE corpse_guid = {wolf}"
    ));
    assert_eq!(kill_group.len(), 1, "{kill_group:?}");
    assert_eq!(number::<u64>(&kill_group[0], "group_id"), GROUP);
    assert_eq!(
        number::<u64>(&kill_group[0], "looter_guid"),
        tagger,
        "a free-for-all kill keeps the tagger as its looter"
    );
}

fn realm(name: &str) -> (Standalone, String) {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    let credentials = serde_json::to_string(&vec![0u8; 32]).unwrap();
    shard.assert_call(
        "provision_account",
        &["\"LOOTTAG\"", &credentials, &credentials],
    );
    let account =
        shard.query_rows("SELECT id FROM game_account WHERE username = 'LOOTTAG'")[0]["id"].clone();
    // No creature acts on the stopped clock; the seeded wolf goes so that a test's own is unique.
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    for table in ["game_creature_spawn", "game_world_entity"] {
        shard.assert_sql(&format!(
            "DELETE FROM {table} WHERE entry = {TEST_WOLF_ENTRY}"
        ));
    }
    (shard, account)
}

fn character(shard: &Standalone, account: &str, name: &str) -> u64 {
    shard.assert_call(
        "create_character",
        &[
            account,
            &format!("\"{name}\""),
            HUMAN,
            "1",
            "0",
            "0",
            "0",
            "0",
            "0",
            "0",
        ],
    );
    number(
        &shard.query_rows(&format!(
            "SELECT guid FROM game_character WHERE name = '{name}'"
        ))[0],
        "guid",
    )
}

fn spawn(shard: &Standalone, guid: u64) {
    shard.assert_call("debug_spawn_player_entity", &[&guid.to_string()]);
}

fn position(shard: &Standalone, guid: u64) -> (u32, f32, f32, f32) {
    let row = shard
        .query_rows(&format!(
            "SELECT map_id, x, y, z FROM game_world_entity WHERE guid = {guid}"
        ))
        .remove(0);
    (
        number(&row, "map_id"),
        number(&row, "x"),
        number(&row, "y"),
        number(&row, "z"),
    )
}

/// Brings `guid` into the world `offset` yards along +x from `anchor`, whatever its race's start.
fn spawn_beside(shard: &Standalone, guid: u64, anchor: u64, offset: f32) {
    let (map_id, x, y, z) = position(shard, anchor);
    shard.assert_sql(&format!(
        "UPDATE game_character SET map_id = {map_id}, x = {}, y = {y}, z = {z} WHERE guid = {guid}",
        x + offset
    ));
    spawn(shard, guid);
}

fn group(shard: &Standalone, members: &[u64]) {
    shard.insert_row(
        "game_group",
        &[("group_id", &GROUP), ("leader_guid", &members[0])],
    );
    let no_identity = format!("0x{}", "00".repeat(32));
    for (id, character_guid) in (GROUP * 1_000..).zip(members) {
        shard.insert_row(
            "game_group_member",
            &[
                ("id", &id),
                ("group_id", &GROUP),
                ("character_guid", character_guid),
                ("owner_identity", &no_identity),
            ],
        );
    }
}

/// A quest asking `guid` for four test wolves.
fn kill_quest(shard: &Standalone, guid: u64) {
    if shard
        .query_rows(&format!(
            "SELECT entry FROM game_quest_template WHERE entry = {KILL_QUEST}"
        ))
        .is_empty()
    {
        shard.insert_row(
            "game_quest_template",
            &[
                ("entry", &KILL_QUEST),
                ("quest_level", &1),
                ("title", &"Loot Tag quest"),
                ("zone_or_sort", &12),
            ],
        );
        shard.insert_row(
            "game_quest_objective",
            &[
                ("id", &u64::from(KILL_QUEST)),
                ("quest_entry", &KILL_QUEST),
                ("obj_index", &0),
                ("target_entry", &TEST_WOLF_ENTRY),
                ("required_count", &4),
            ],
        );
    }
    shard.assert_call(
        "debug_grant_quest",
        &[&guid.to_string(), &KILL_QUEST.to_string()],
    );
}

fn kills(shard: &Standalone, guid: u64) -> String {
    shard.query_rows(&format!(
        "SELECT counts FROM game_character_quest WHERE character_guid = {guid} AND quest_entry = {KILL_QUEST}"
    ))[0]["counts"]
        .clone()
}

fn xp(shard: &Standalone, guid: u64) -> u32 {
    number(
        &shard.query_rows(&format!(
            "SELECT xp FROM game_world_entity WHERE guid = {guid}"
        ))[0],
        "xp",
    )
}

/// A level 1 test wolf beside `tagger` that `tagger` tagged alone.
fn tagged_wolf(shard: &Standalone, tagger: u64) -> u64 {
    shard.assert_call(
        "debug_spawn_at_feet",
        &[&tagger.to_string(), &TEST_WOLF_ENTRY.to_string(), "1.0"],
    );
    let wolves = shard.query_rows(&format!(
        "SELECT guid FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY}"
    ));
    assert_eq!(wolves.len(), 1, "the kill target must be unique");
    let wolf: u64 = number(&wolves[0], "guid");
    for table in ["game_creature_quest_tap", "game_creature_quest_tap_member"] {
        shard.insert_row(
            table,
            &[("creature_guid", &wolf), ("character_guid", &tagger)],
        );
    }
    wolf
}

fn kill_wolf(shard: &Standalone, killer: u64) {
    shard.assert_call(
        "debug_kill_nearest",
        &[&killer.to_string(), &TEST_WOLF_ENTRY.to_string()],
    );
}
