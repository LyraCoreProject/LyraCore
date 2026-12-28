#[path = "support/skinning.rs"]
mod skinning;
mod support;

use support::{
    create_warrior, entity_position, insert_test_group, kill_wolf, spawn_character_beside,
};

use lyracore_package_delta::fixture_ids::{FIXTURE_JERKY, TEST_WOLF_ENTRY};
use lyracore_shared::loot_roll::{decode_won, event_kind, vote_kind};
use support::{number, Standalone};

const KILL_QUEST: u32 = 5_093_870;
const GROUP: u64 = 5_093_871;
const HUMAN: &str = "1";
const GROUP_LOOT: u8 = 3;
// vmangos Player::IsAtGroupRewardDistance reaches 74 yards.
const OUT_OF_REWARD_RANGE: f32 = 500.0;

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn loot_tag_owns_threat_lifetime_rewards_and_corpse_eligibility() {
    let mut standalone = Standalone::start("loot-tag");
    standalone.publish_module();
    standalone.assert_call("claim_operator", &[]);
    standalone.assert_call("install_guid_range", &["0"]);
    skinning::give_wolf_skinning_loot(&standalone, 10_000);
    standalone.assert_call("debug_verify_loot_tag_fixture", &[]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_lone_tagger_gets_quest_credit_dead_and_out_of_reward_range() {
    let (shard, account) = realm("loot-tag-lone-quest");
    let tagger = create_warrior(&shard, &account, "Tagger", HUMAN);
    spawn(&shard, tagger);
    kill_quest(&shard, tagger);
    tagged_wolf(&shard, tagger);
    let (_, x, _, _) = entity_position(&shard, tagger);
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
    let tagger = create_warrior(&shard, &account, "Tagger", HUMAN);
    spawn(&shard, tagger);
    tagged_wolf(&shard, tagger);
    let (_, x, _, _) = entity_position(&shard, tagger);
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
    let tagger = create_warrior(&shard, &account, "Tagger", HUMAN);
    let friend = create_warrior(&shard, &account, "Friend", HUMAN);
    spawn(&shard, tagger);
    spawn_character_beside(&shard, friend, tagger, 3.0);
    kill_quest(&shard, friend);
    let wolf = tagged_wolf(&shard, tagger);
    insert_test_group(&shard, GROUP, &[tagger, friend]);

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
    let mut eligible: Vec<u64> = corpse_eligible(&shard, wolf);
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

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_dead_member_in_reach_gets_quest_credit_until_it_releases_its_spirit() {
    let (shard, account) = realm("loot-tag-dead-member-quest");
    let tagger = create_warrior(&shard, &account, "Tagger", HUMAN);
    let body = create_warrior(&shard, &account, "Body", HUMAN);
    let ghost = create_warrior(&shard, &account, "Ghost", HUMAN);
    spawn(&shard, tagger);
    spawn_character_beside(&shard, body, tagger, 3.0);
    spawn_character_beside(&shard, ghost, tagger, 4.0);
    for guid in [tagger, body, ghost] {
        kill_quest(&shard, guid);
    }
    let untouched = kills(&shard, ghost);
    tagged_wolf(&shard, tagger);
    shard.assert_call("debug_set_health", &[&body.to_string(), "0"]);
    release_spirit(&shard, ghost);
    move_beside(&shard, ghost, tagger, 4.0);
    insert_test_group(&shard, GROUP, &[tagger, body, ghost]);

    kill_wolf(&shard, tagger);

    assert_eq!(kills(&shard, tagger), "1");
    assert_eq!(
        kills(&shard, body),
        "1",
        "vmangos RewardGroupAtKill_helper credits a dead member that has not released"
    );
    assert_eq!(
        kills(&shard, ghost),
        untouched,
        "a member with PLAYER_FLAGS_GHOST gets no quest credit"
    );
    assert!(xp(&shard, tagger) > 0);
    assert_eq!(xp(&shard, body), 0, "experience goes only to the living");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn dead_members_in_reach_may_loot_and_roll_unless_only_their_corpse_is_in_reach() {
    let (shard, account) = realm("loot-tag-dead-member-loot");
    let tagger = create_warrior(&shard, &account, "Tagger", HUMAN);
    let body = create_warrior(&shard, &account, "Body", HUMAN);
    let ghost = create_warrior(&shard, &account, "Ghost", HUMAN);
    let wanderer = create_warrior(&shard, &account, "Wanderer", HUMAN);
    let far = create_warrior(&shard, &account, "Far", HUMAN);
    spawn(&shard, tagger);
    spawn_character_beside(&shard, body, tagger, 3.0);
    spawn_character_beside(&shard, ghost, tagger, 4.0);
    spawn_character_beside(&shard, wanderer, tagger, 5.0);
    spawn_character_beside(&shard, far, tagger, OUT_OF_REWARD_RANGE);
    jerky_drop(&shard);
    let wolf = tagged_wolf(&shard, tagger);
    shard.assert_call("debug_set_health", &[&body.to_string(), "0"]);
    release_spirit(&shard, ghost);
    move_beside(&shard, ghost, tagger, 4.0);
    release_spirit(&shard, wanderer);
    move_beside(&shard, wanderer, tagger, OUT_OF_REWARD_RANGE);
    insert_test_group(&shard, GROUP, &[tagger, body, ghost, wanderer, far]);
    group_loot(&shard);

    kill_wolf(&shard, tagger);

    assert_eq!(
        sorted(corpse_eligible(&shard, wolf)),
        sorted(vec![tagger, body, ghost, wanderer]),
        "vmangos Loot::FillPlayerDependentLoot admits a dead member at its body or its Corpse"
    );
    let rolls = guids(
        &shard,
        &format!("SELECT id FROM game_loot_roll WHERE corpse_guid = {wolf}"),
        "id",
    );
    assert_eq!(rolls.len(), 1, "the jerky goes to a Loot Roll");
    assert_eq!(
        sorted(guids(
            &shard,
            &format!(
                "SELECT voter_guid FROM game_loot_roll_vote WHERE roll_id = {}",
                rolls[0]
            ),
            "voter_guid",
        )),
        sorted(vec![tagger, body, ghost]),
        "vmangos Group::StartLootRoll asks for the member itself in reach"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_lone_looter_beside_a_member_reached_only_by_its_corpse_loots_without_a_roll() {
    let (shard, account) = realm("loot-tag-corpse-only-member");
    let tagger = create_warrior(&shard, &account, "Tagger", HUMAN);
    let wanderer = create_warrior(&shard, &account, "Wanderer", HUMAN);
    spawn(&shard, tagger);
    spawn_character_beside(&shard, wanderer, tagger, 5.0);
    jerky_drop(&shard);
    let wolf = tagged_wolf(&shard, tagger);
    release_spirit(&shard, wanderer);
    move_beside(&shard, wanderer, tagger, OUT_OF_REWARD_RANGE);
    insert_test_group(&shard, GROUP, &[tagger, wanderer]);
    group_loot(&shard);

    let before = jerky_held(&shard, tagger);
    kill_wolf(&shard, tagger);

    assert_eq!(
        sorted(corpse_eligible(&shard, wolf)),
        sorted(vec![tagger, wanderer])
    );
    assert!(
        guids(
            &shard,
            &format!("SELECT id FROM game_loot_roll WHERE corpse_guid = {wolf}"),
            "id",
        )
        .is_empty(),
        "vmangos Group::StartLootRoll gives a single roller the item at once"
    );
    assert_eq!(jerky_held(&shard, tagger), before + 1);
    let wins = shard.query_rows(&format!(
        "SELECT recipient_guid, other_guid, payload FROM game_group_event WHERE kind = {}",
        event_kind::ROLL_WON
    ));
    assert_eq!(wins.len(), 1);
    assert_eq!(number::<u64>(&wins[0], "recipient_guid"), tagger);
    assert_eq!(number::<u64>(&wins[0], "other_guid"), tagger);
    assert_eq!(
        decode_won(wins[0]["payload"].trim_matches('"')),
        Some((wolf, 0, FIXTURE_JERKY, 100, vote_kind::NEED, 0))
    );
}

fn jerky_held(shard: &Standalone, guid: u64) -> u32 {
    shard
        .query_rows(&format!(
            "SELECT stack_count FROM game_item_instance WHERE owner_guid = {guid} AND entry = {FIXTURE_JERKY}"
        ))
        .iter()
        .map(|row| number::<u32>(row, "stack_count"))
        .sum()
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn need_before_greed_awards_only_the_member_who_meets_the_level_requirement() {
    let (shard, account) = realm("loot-tag-need-before-greed");
    let tagger = create_warrior(&shard, &account, "Tagger", HUMAN);
    let veteran = create_warrior(&shard, &account, "Veteran", HUMAN);
    spawn(&shard, tagger);
    spawn_character_beside(&shard, veteran, tagger, 3.0);
    jerky_drop(&shard);
    shard.assert_sql(&format!(
        "UPDATE game_creature_template SET money_min = 0, money_max = 0 WHERE entry = {TEST_WOLF_ENTRY}"
    ));
    let wolf = tagged_wolf(&shard, tagger);
    insert_test_group(&shard, GROUP, &[tagger, veteran]);
    shard.assert_sql(&format!(
        "UPDATE game_group SET loot_method = 4, loot_threshold = 2 WHERE group_id = {GROUP}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET level = 60 WHERE guid = {veteran}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET quality = 2, required_level = 60, allowed_class = 1, allowed_race = 1 WHERE entry = {FIXTURE_JERKY}"
    ));
    let before = jerky_held(&shard, veteran);

    kill_wolf(&shard, tagger);

    assert_eq!(jerky_held(&shard, veteran), before + 1);
    assert!(shard
        .query_rows(&format!(
            "SELECT id FROM game_corpse_loot WHERE corpse_guid = {wolf}"
        ))
        .is_empty());
    assert!(shard.query_rows("SELECT id FROM game_loot_roll").is_empty());
    let corpse = shard.query_rows(&format!(
        "SELECT dynamic_flags FROM game_world_entity WHERE guid = {wolf}"
    ));
    let flags: u32 = number(&corpse[0], "dynamic_flags");
    assert_eq!(
        flags & lyracore_shared::constants::unit_dynamic_flags::LOOTABLE,
        0
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn master_loot_holds_the_item_even_with_one_eligible_member() {
    let (shard, account) = realm("loot-tag-sole-master");
    let tagger = create_warrior(&shard, &account, "Tagger", HUMAN);
    let master = create_warrior(&shard, &account, "Master", HUMAN);
    spawn(&shard, tagger);
    spawn_character_beside(&shard, master, tagger, OUT_OF_REWARD_RANGE);
    jerky_drop(&shard);
    let wolf = tagged_wolf(&shard, tagger);
    insert_test_group(&shard, GROUP, &[tagger, master]);
    shard.assert_sql(&format!(
        "UPDATE game_group SET loot_method = 2, loot_threshold = 0, master_looter_guid = {master} WHERE group_id = {GROUP}"
    ));

    kill_wolf(&shard, tagger);

    assert_eq!(
        guids(
            &shard,
            &format!("SELECT looter_guid FROM game_corpse_kill_group WHERE corpse_guid = {wolf}"),
            "looter_guid"
        ),
        [master]
    );
    assert_eq!(
        shard.query_rows(&format!(
            "SELECT master_only FROM game_corpse_loot WHERE corpse_guid = {wolf}"
        ))[0]["master_only"],
        "true"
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
    prepare_kill_target(&shard);
    (shard, account)
}

fn prepare_kill_target(shard: &Standalone) {
    // No creature acts on the stopped clock; the seeded wolf goes so that a test's own is unique.
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    for table in ["game_creature_spawn", "game_world_entity"] {
        shard.assert_sql(&format!(
            "DELETE FROM {table} WHERE entry = {TEST_WOLF_ENTRY}"
        ));
    }
}

fn spawn(shard: &Standalone, guid: u64) {
    shard.assert_call("debug_spawn_player_entity", &[&guid.to_string()]);
}

/// Kills `guid` where it stands and releases its spirit, which leaves its Corpse there.
fn release_spirit(shard: &Standalone, guid: u64) {
    shard.assert_call("debug_set_health", &[&guid.to_string(), "0"]);
    shard.assert_call("debug_repop", &[&guid.to_string()]);
}

fn move_beside(shard: &Standalone, guid: u64, anchor: u64, offset: f32) {
    let (map_id, x, y, z) = entity_position(shard, anchor);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET map_id = {map_id}, x = {}, y = {y}, z = {z} WHERE guid = {guid}",
        x + offset
    ));
}

fn ping(wire: &mut support::ReducerConnection) {
    wire.call(
        "native_world_receive",
        serde_json::json!([0x1dcu32, vec![0u8; 8]]),
    )
    .unwrap();
}

fn corpse_eligible(shard: &Standalone, corpse: u64) -> Vec<u64> {
    guids(
        shard,
        &format!(
            "SELECT eligible_guid FROM game_corpse_loot_eligible WHERE corpse_guid = {corpse}"
        ),
        "eligible_guid",
    )
}

fn guids(shard: &Standalone, sql: &str, column: &str) -> Vec<u64> {
    shard
        .query_rows(sql)
        .iter()
        .map(|row| number(row, column))
        .collect()
}

fn sorted(mut guids: Vec<u64>) -> Vec<u64> {
    guids.sort_unstable();
    guids
}

fn jerky_drop(shard: &Standalone) {
    shard.assert_sql(&format!(
        "DELETE FROM game_creature_loot WHERE creature_entry = {TEST_WOLF_ENTRY}"
    ));
    shard.insert_row(
        "game_creature_loot",
        &[
            ("id", &5_093_872u64),
            ("creature_entry", &TEST_WOLF_ENTRY),
            ("item_entry", &FIXTURE_JERKY),
            ("chance_bp", &10_000u32),
            ("count", &1u32),
        ],
    );
}

/// The Group rolls for every item, whatever its quality.
fn group_loot(shard: &Standalone) {
    shard.assert_sql(&format!(
        "UPDATE game_group SET loot_method = {GROUP_LOOT}, loot_threshold = 0 WHERE group_id = {GROUP}"
    ));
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

fn spawn_wolf(shard: &Standalone, tagger: u64) -> u64 {
    shard.assert_call(
        "debug_spawn_at_feet",
        &[&tagger.to_string(), &TEST_WOLF_ENTRY.to_string(), "1.0"],
    );
    let wolves = shard.query_rows(&format!(
        "SELECT guid FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY}"
    ));
    assert_eq!(wolves.len(), 1, "the kill target must be unique");
    number(&wolves[0], "guid")
}

/// A level 1 test wolf beside `tagger` that `tagger` tagged alone.
fn tagged_wolf(shard: &Standalone, tagger: u64) -> u64 {
    let wolf = spawn_wolf(shard, tagger);
    for table in ["game_creature_quest_tap", "game_creature_quest_tap_member"] {
        shard.insert_row(
            table,
            &[("creature_guid", &wolf), ("character_guid", &tagger)],
        );
    }
    wolf
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_offline_master_hands_the_kill_to_the_online_leader() {
    let (shard, account) = realm("loot-tag-master-replaced");
    let leader = create_warrior(&shard, &account, "Leader", HUMAN);
    let master = create_warrior(&shard, &account, "Master", HUMAN);
    spawn(&shard, leader);
    jerky_drop(&shard);
    let wolf = tagged_wolf(&shard, leader);
    insert_test_group(&shard, GROUP, &[leader, master]);
    shard.assert_sql(&format!(
        "UPDATE game_group SET loot_method = 2, loot_threshold = 0, master_looter_guid = {master} WHERE group_id = {GROUP}"
    ));
    kill_wolf(&shard, leader);
    assert_eq!(
        guids(
            &shard,
            "SELECT master_looter_guid FROM game_group",
            "master_looter_guid"
        ),
        [leader]
    );
    assert_eq!(
        guids(
            &shard,
            &format!("SELECT looter_guid FROM game_corpse_kill_group WHERE corpse_guid = {wolf}"),
            "looter_guid"
        ),
        [leader]
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_offline_master_without_a_replacement_switches_to_uncommon_group_loot() {
    let (shard, account) = realm("loot-tag-master-fallback");
    let leader = create_warrior(&shard, &account, "Leader", HUMAN);
    let tagger = create_warrior(&shard, &account, "Tagger", HUMAN);
    spawn(&shard, tagger);
    jerky_drop(&shard);
    let wolf = tagged_wolf(&shard, tagger);
    insert_test_group(&shard, GROUP, &[leader, tagger]);
    shard.assert_sql(&format!(
        "UPDATE game_group SET loot_method = 2, loot_threshold = 0, master_looter_guid = {leader} WHERE group_id = {GROUP}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET quality = 1 WHERE entry = {FIXTURE_JERKY}"
    ));
    kill_wolf(&shard, tagger);
    let group = &shard
        .query_rows("SELECT loot_method, loot_threshold, master_looter_guid FROM game_group")[0];
    assert_eq!(group["loot_method"], "3");
    assert_eq!(group["loot_threshold"], "2");
    assert_eq!(group["master_looter_guid"], "0");
    let row = &shard.query_rows(&format!("SELECT designated_looter_guid, under_threshold FROM game_corpse_loot WHERE corpse_guid = {wolf}"))[0];
    assert_eq!(row["designated_looter_guid"], tagger.to_string());
    assert_eq!(row["under_threshold"], "true");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn need_before_greed_uses_stored_armor_skill_even_for_two_of_the_same_class() {
    let (shard, account) = realm("loot-tag-armor-skill");
    let tagger = create_warrior(&shard, &account, "Tagger", HUMAN);
    let trained = create_warrior(&shard, &account, "Trained", HUMAN);
    spawn(&shard, tagger);
    spawn_character_beside(&shard, trained, tagger, 3.0);
    jerky_drop(&shard);
    tagged_wolf(&shard, tagger);
    insert_test_group(&shard, GROUP, &[tagger, trained]);
    shard.assert_sql(&format!(
        "UPDATE game_group SET loot_method = 4, loot_threshold = 2 WHERE group_id = {GROUP}"
    ));
    shard.assert_sql(&format!("UPDATE game_item_template SET quality = 2, class = 4, subclass = 1, allowed_class = 1, allowed_race = 1 WHERE entry = {FIXTURE_JERKY}"));
    for (guid, current) in [(tagger, 0), (trained, 1)] {
        shard.insert_row(
            "game_player_skill",
            &[
                ("id", &(GROUP * 1_000 + guid)),
                ("character_guid", &guid),
                ("owner_identity", &format!("0x{}", "00".repeat(32))),
                ("skill_line", &415),
                ("current", &current),
                ("max_rank", &1),
            ],
        );
    }
    let before = jerky_held(&shard, trained);
    kill_wolf(&shard, tagger);
    assert_eq!(jerky_held(&shard, trained), before + 1);
    assert!(shard.query_rows("SELECT id FROM game_loot_roll").is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn instant_kill_logs_the_tap_once_for_solo_party_and_only_the_taps_raid_subgroup() {
    use lyracore_shared::spell::taxonomy::{CAST_FLAG_ALWAYS_HIT, E_INSTAKILL, T_TARGET_ENEMY};
    use serde_json::json;
    use support::{enter_viewer, enter_viewer_beside, NativeAudience};
    for mode in ["solo", "party", "raid"] {
        let mut shard = Standalone::start(&format!("kill-log-{mode}"));
        shard.publish_module();
        shard.assert_call("claim_operator", &[]);
        shard.assert_call("install_guid_range", &["0"]);
        prepare_kill_target(&shard);
        let (tap, mut wire) = enter_viewer(&shard, "Tapper");
        let (mate, peer) = enter_viewer_beside(&shard, "Helper", tap);
        let (other, outsider) = enter_viewer_beside(&shard, "Finisher", tap);
        if mode == "party" {
            support::stage_group(&shard, tap, &[mate]);
        } else if mode == "raid" {
            shard.assert_call(
                "debug_stage_meeting_stone_group",
                &[&tap.to_string(), &json!([mate, other]).to_string(), "true"],
            );
            shard.assert_sql(&format!(
                "UPDATE game_group_member SET raid_slot = 1 WHERE character_guid = {other}"
            ));
        }
        shard.insert_row(
            "game_spell",
            &[
                ("spell_id", &18761),
                ("name", &"Instant kill"),
                ("range_yd", &40),
                ("is_negative", &true),
                ("cast_flags", &CAST_FLAG_ALWAYS_HIT),
            ],
        );
        shard.insert_row(
            "game_spell_effect",
            &[
                (
                    "id",
                    &lyracore_package_delta::packed_spell_effect_id(18761, 0),
                ),
                ("spell_id", &18761),
                ("kind", &E_INSTAKILL),
                ("target", &T_TARGET_ENEMY),
            ],
        );
        let victim = tagged_wolf(&shard, tap);
        wire.drain_packets();
        let finisher = if mode == "solo" { tap } else { other };
        shard.assert_call(
            "debug_force_cast_at",
            &[&finisher.to_string(), "18761", &victim.to_string()],
        );
        ping(&mut wire);
        let packets = wire.drain_packets();
        assert!(
            packets.iter().any(|p| p.opcode == Some(815)),
            "{mode}: no instakill"
        );
        let expected = [tap.to_le_bytes(), victim.to_le_bytes()].concat();
        let mut recipients = Vec::new();
        for packet in packets.iter().filter(|p| p.opcode == Some(501)) {
            assert_eq!(packet.body, expected);
            let NativeAudience::Connection(to) = packet.audience else {
                panic!("kill broadcast to unrelated players")
            };
            recipients.push(to);
        }
        let mut wanted = vec![wire.connection_id()];
        if mode != "solo" {
            wanted.push(peer.connection_id());
        }
        recipients.sort_unstable();
        wanted.sort_unstable();
        assert_eq!(
            recipients,
            wanted,
            "{mode}, outside connection {}",
            outsider.connection_id()
        );
        shard.assert_call("debug_set_health", &[&other.to_string(), "0"]);
        ping(&mut wire);
        assert!(
            !wire.drain_packets().iter().any(|p| p.opcode == Some(501)),
            "uncredited death"
        );
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn lethal_spell_damage_precedes_the_kill_and_attack_stop() {
    use lyracore_shared::spell::taxonomy::{
        CAST_FLAG_ALWAYS_HIT, CAST_FLAG_IGNORE_RESISTANCES, E_DAMAGE, T_TARGET_ENEMY,
    };
    let mut shard = Standalone::start("lethal-log-order");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    prepare_kill_target(&shard);
    let (tap, mut wire) = support::enter_viewer(&shard, "Tapper");
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &26667),
            ("name", &"Lethal hit"),
            ("range_yd", &40),
            ("is_negative", &true),
            ("school_mask", &1),
            (
                "cast_flags",
                &(CAST_FLAG_ALWAYS_HIT | CAST_FLAG_IGNORE_RESISTANCES),
            ),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            (
                "id",
                &lyracore_package_delta::packed_spell_effect_id(26667, 0),
            ),
            ("spell_id", &26667),
            ("kind", &E_DAMAGE),
            ("target", &T_TARGET_ENEMY),
            ("base_points", &99170),
        ],
    );
    jerky_drop(&shard);
    let victim = spawn_wolf(&shard, tap);
    shard.assert_call("debug_engage", &[&victim.to_string(), &tap.to_string()]);
    assert!(shard
        .query_rows(&format!(
            "SELECT character_guid FROM game_creature_quest_tap WHERE creature_guid = {victim}"
        ))
        .is_empty());
    wire.drain_packets();
    shard.assert_call(
        "debug_force_cast_at",
        &[&tap.to_string(), "26667", &victim.to_string()],
    );
    ping(&mut wire);
    let packets = wire.drain_packets();
    let opcodes: Vec<_> = packets.iter().filter_map(|p| p.opcode).collect();
    let index = |opcode| {
        opcodes
            .iter()
            .position(|&op| op == opcode)
            .unwrap_or_else(|| panic!("missing {opcode} in {opcodes:?}"))
    };
    use lyracore_protocol::codec::{update_mask::idx, values_mask::parse_values_updates};
    let flags: Vec<_> = packets
        .iter()
        .filter(|p| p.opcode == Some(169))
        .flat_map(|p| parse_values_updates(&p.body))
        .filter(|update| update.guid == victim)
        .flat_map(|update| update.fields)
        .filter_map(|(field, value)| (field == idx::UNIT_DYNAMIC_FLAGS).then_some(value))
        .collect();
    assert_eq!(flags, [13], "only the lootable, tapped corpse is visible");
    assert_eq!(opcodes.iter().filter(|&&op| op == 592).count(), 1);
    assert!(
        index(592) < index(501) && index(501) < index(324),
        "{opcodes:?}"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_full_stack_merge_destroys_only_the_temporary_item() {
    let mut shard = Standalone::start("grant-merge");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    prepare_kill_target(&shard);
    let (owner, mut wire) = support::enter_viewer(&shard, "Stacker");
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET max_stack = 20 WHERE entry = {FIXTURE_JERKY}"
    ));
    let grant = || {
        shard.assert_call(
            "debug_grant_item",
            &[&owner.to_string(), &FIXTURE_JERKY.to_string(), "1"],
        )
    };
    let stacks = || {
        shard.query_rows(&format!("SELECT guid, stack_count FROM game_item_instance WHERE owner_guid = {owner} AND entry = {FIXTURE_JERKY}"))
    };
    grant();
    let before = stacks();
    assert_eq!(before.len(), 1);
    ping(&mut wire);
    wire.drain_packets();
    grant();
    ping(&mut wire);
    let packets = wire.drain_packets();
    let destroy: Vec<_> = packets
        .iter()
        .enumerate()
        .filter(|(_, p)| p.opcode == Some(170))
        .collect();
    assert_eq!(destroy.len(), 1);
    let id = u64::from_le_bytes(destroy[0].1.body[..8].try_into().unwrap());
    assert_ne!(id, 0);
    assert_ne!(id, number::<u64>(&before[0], "guid"));
    assert!(destroy[0].0 < packets.iter().position(|p| p.opcode == Some(358)).unwrap());
    let after = stacks();
    assert_eq!(after.len(), 1);
    assert_eq!(after[0]["guid"], before[0]["guid"]);
    assert_eq!(
        number::<u32>(&after[0], "stack_count"),
        number::<u32>(&before[0], "stack_count") + 1
    );
}
