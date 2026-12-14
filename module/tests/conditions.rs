mod support;

use lyracore_package_delta::fixture_ids::{
    FIXTURE_BLADE, FIXTURE_JERKY, SCENARIO_QUEST, SCENARIO_QUESTGIVER_ENTRY, SCENARIO_VENDOR_ENTRY,
    TEST_WOLF_ENTRY,
};
use lyracore_shared::condition::ConditionKind;
use lyracore_shared::faction::{TEAM_ALLIANCE, TEAM_HORDE};
use support::Standalone;

/// The seeded Human Tester, whose Account the tests lower to GM level 0.
const CHARACTER: u64 = 1;
/// Holds while the Character carries `FIXTURE_BLADE`.
const CARRIES_BLADE: u32 = 931_001;

fn insert_condition(
    shard: &Standalone,
    id: u32,
    kind: ConditionKind,
    [value_1, value_2]: [u32; 2],
) {
    shard.insert_row(
        "game_gossip_condition",
        &[
            ("condition_id", &id),
            ("kind", &kind.code()),
            ("value_1", &value_1),
            ("value_2", &value_2),
            ("value_3", &0u32),
            ("value_4", &0u32),
            ("flags", &0u8),
        ],
    );
}

fn realm(name: &str) -> Standalone {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    shard.assert_call("debug_spawn_player_entity", &[&CHARACTER.to_string()]);
    shard.assert_call("set_gm_level", &["\"Tester\"", "0"]);
    insert_condition(
        &shard,
        CARRIES_BLADE,
        ConditionKind::Item,
        [FIXTURE_BLADE, 1],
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
    shard.assert_call("set_gm_level", &["\"Tester\"", "3"]);
    buy().expect("a GM sees every offer");
    shard.assert_call("set_gm_level", &["\"Tester\"", "0"]);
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

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn trigger_scripts_share_a_timer_per_trigger_and_instance_until_the_expiry_second() {
    use lyracore_shared::eventai::ScriptTable;
    use support::number;

    let shard = realm("condition-trigger-script");
    let visitor = provision_second(&shard, 1);
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    let table = ScriptTable::AreaTrigger;
    let packed = format!("{},1125;0,0,0,source>source,failure-policy:continue~60000,0,1,source>selected,turn-to-target", table as u8);
    shard.assert_call("debug_load_scripts", &[&format!("{packed:?}")]);
    for id in [5_152_200u32, 5_152_201] {
        shard.insert_row(
            "game_area_trigger",
            &[
                ("id", &id),
                ("radius", &5.0f32),
                ("condition_id", &CARRIES_BLADE),
                ("cooldown", &30u32),
                ("script_id", &1125u32),
            ],
        );
    }
    let enter = |player: u64, trigger: &str| {
        shard.assert_call("debug_enter_areatrigger", &[&player.to_string(), trigger]);
    };
    let runs = || {
        shard.query_rows(&format!(
            "SELECT source_guid, selected_guid FROM game_creature_ai_relay_run WHERE relay_id = {}",
            table.relay_id(1125).unwrap()
        ))
    };
    enter(CHARACTER, "5152200");
    assert!(
        runs().is_empty(),
        "a failed condition leaves the timer free"
    );
    grant_blade(&shard, CHARACTER);
    grant_blade(&shard, visitor);
    enter(CHARACTER, "5152200");
    shard.insert_row("game_tavern_area_trigger", &[("trigger_id", &5_152_200u32)]);
    enter(visitor, "5152200");
    assert_eq!(
        shard.query_rows(&format!(
            "SELECT resting FROM game_world_entity WHERE guid = {visitor}"
        ))[0]["resting"],
        "true",
        "the timer does not block inn rest"
    );
    let first = runs();
    assert_eq!(first.len(), 1);
    assert_eq!(number::<u64>(&first[0], "source_guid"), CHARACTER);
    assert_eq!(number::<u64>(&first[0], "selected_guid"), CHARACTER);
    enter(visitor, "5152201");
    assert_eq!(
        runs().len(),
        2,
        "the script id is shared, the cooldown is not"
    );
    shard.assert_call("debug_advance_roll_batch", &["599"]);
    enter(visitor, "5152200");
    assert_eq!(runs().len(), 2);
    shard.assert_call("debug_advance_roll_batch", &["1"]);
    enter(visitor, "5152200");
    assert_eq!(runs().len(), 3);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET instance_id = 77 WHERE guid = {visitor}"
    ));
    enter(visitor, "5152200");
    assert_eq!(runs().len(), 4);
}

const PARTY: u64 = 931_010;

/// A second Character, a Warrior of `race`, on an Account of its own at GM level 0.
fn provision_second(shard: &Standalone, race: u8) -> u64 {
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
            &race.to_string(),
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
    let second = provision_second(&shard, 1);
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
    (second, jerky_on(&shard, wolf))
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_conditional_drop_keeps_its_condition_when_one_member_qualifies() {
    let (_, rows) = party_jerky("condition-loot-first", [true, false]);
    assert_eq!(rows, [(0, CARRIES_BLADE)]);
    let (_, rows) = party_jerky("condition-loot-second", [false, true]);
    assert_eq!(rows, [(0, CARRIES_BLADE)]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_conditional_drop_keeps_its_condition_when_all_or_no_members_qualify() {
    let (_, rows) = party_jerky("condition-loot-all", [true, true]);
    assert_eq!(rows, [(0, CARRIES_BLADE)]);
    let (_, rows) = party_jerky("condition-loot-none", [false, false]);
    assert_eq!(rows, [(0, CARRIES_BLADE)]);
}

fn jerky_on(shard: &Standalone, corpse: u64) -> Vec<(u64, u32)> {
    let mut rows: Vec<(u64, u32)> = shard
        .query_rows(&format!(
            "SELECT reserved_for, condition_id FROM game_corpse_loot \
             WHERE corpse_guid = {corpse} AND item_entry = {FIXTURE_JERKY}"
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
    rows
}

/// As the Ectoplasmic Distiller rows: an ungrouped row whose condition asks for an Aura on the
/// looter, which vmangos checks for each looter and never at the roll.
#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_looter_can_gain_the_required_aura_after_the_kill() {
    // `debug_fill_aura_slots` gives buff slot 0 spell 9_000_000.
    const SLOT_ZERO_BUFF: u32 = 9_000_000;
    const HAS_BUFF: u32 = 931_050;
    let shard = realm("condition-loot-aura");
    insert_condition(&shard, HAS_BUFF, ConditionKind::Aura, [SLOT_ZERO_BUFF, 0]);
    shard.assert_sql(&format!(
        "DELETE FROM game_creature_loot WHERE creature_entry = {TEST_WOLF_ENTRY}"
    ));
    shard.insert_row(
        "game_creature_loot",
        &[
            ("id", &931_051u64),
            ("creature_entry", &TEST_WOLF_ENTRY),
            ("item_entry", &FIXTURE_JERKY),
            ("chance_bp", &10_000u32),
            ("count", &1u32),
            ("condition_id", &HAS_BUFF),
        ],
    );
    let kill = || {
        let wolf = spawn_beside(&shard, TEST_WOLF_ENTRY);
        shard.assert_call(
            "debug_apply_damage",
            &[&wolf.to_string(), "1", &CHARACTER.to_string()],
        );
        shard.assert_call(
            "debug_kill_creature",
            &[&CHARACTER.to_string(), &wolf.to_string()],
        );
        wolf
    };

    let wolf = kill();
    assert_eq!(jerky_on(&shard, wolf), [(0, HAS_BUFF)]);
    let take = || {
        outcome(
            &shard,
            "debug_take_loot",
            &[&CHARACTER.to_string(), &wolf.to_string(), "0"],
        )
    };
    take().expect_err("the looter has no Aura");
    shard.assert_call(
        "debug_fill_aura_slots",
        &[&CHARACTER.to_string(), &CHARACTER.to_string(), "false", "1"],
    );
    take().expect("the Aura now allows the original drop");
    assert!(jerky_on(&shard, wolf).is_empty());
}

/// A chest has no owner, as vmangos `TEAM_CROSSFACTION`: a Horde opener's fill still rolls the
/// grouped Alliance row, which only an Alliance viewer sees and takes.
#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_chest_shows_each_opener_only_the_rows_its_team_condition_allows() {
    const ALLIANCE_ONLY: u32 = 931_060;
    const HORDE_ONLY: u32 = 931_061;
    const CHEST_ENTRY: u32 = 931_062;
    const CHEST_LOOT_ID: u32 = 931_063;
    let shard = realm("condition-chest");
    let horde = provision_second(&shard, 2);
    insert_condition(
        &shard,
        ALLIANCE_ONLY,
        ConditionKind::Team,
        [TEAM_ALLIANCE, 0],
    );
    insert_condition(&shard, HORDE_ONLY, ConditionKind::Team, [TEAM_HORDE, 0]);
    for (id, item, condition, group) in [
        (931_064u64, FIXTURE_JERKY, ALLIANCE_ONLY, 1u32),
        (931_065, FIXTURE_BLADE, HORDE_ONLY, 0),
    ] {
        shard.insert_row(
            "game_gameobject_loot",
            &[
                ("id", &id),
                ("loot_id", &CHEST_LOOT_ID),
                ("item_entry", &item),
                ("chance_bp", &10_000u32),
                ("count", &1u32),
                ("group_id", &group),
                ("condition_id", &condition),
            ],
        );
    }
    for guid in [CHARACTER, horde] {
        shard.assert_sql(&format!(
            "UPDATE game_world_entity SET map_id = 0, x = 100, y = 100, z = 100 WHERE guid = {guid}"
        ));
    }
    shard.assert_call(
        "debug_spawn_gameobject",
        &[
            &CHEST_ENTRY.to_string(),
            "3",
            "0",
            "0",
            "0",
            "100",
            "100",
            "100",
            &CHEST_LOOT_ID.to_string(),
            "0",
            "0",
            "0",
        ],
    );
    let chest = shard.query_rows(&format!(
        "SELECT guid FROM game_gameobject WHERE template_entry = {CHEST_ENTRY}"
    ))[0]["guid"]
        .clone();
    let open = |guid: u64| shard.assert_call("debug_use_gameobject", &[&guid.to_string(), &chest]);
    let slot_of = |item: u32| {
        shard.query_rows(&format!(
            "SELECT slot, condition_id FROM game_corpse_loot \
             WHERE corpse_guid = {chest} AND item_entry = {item}"
        ))[0]["slot"]
            .clone()
    };
    let take = |guid: u64, item: u32| {
        outcome(
            &shard,
            "debug_take_loot",
            &[&guid.to_string(), &chest, &slot_of(item)],
        )
    };

    open(horde);
    take(horde, FIXTURE_JERKY).expect_err("the jerky is for the Alliance");
    take(horde, FIXTURE_BLADE).expect("the blade is for the Horde");
    open(CHARACTER);
    take(CHARACTER, FIXTURE_JERKY).expect("a later Alliance opener takes the jerky");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_quest_requires_a_nearby_creature_object_and_other_living_player() {
    const ALL: u32 = 931_070;
    const GIVER: u32 = 931_071;
    const OBJECT: u32 = 931_072;
    const PLAYER: u32 = 931_073;
    const ENTRY: u32 = 931_074;
    let shard = realm("condition-nearby");
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET map_id = 0, x = 100, y = 100, z = 100 WHERE guid = {CHARACTER}"
    ));
    let giver = spawn_beside(&shard, SCENARIO_QUESTGIVER_ENTRY);
    insert_condition(&shard, ALL, ConditionKind::All, [GIVER, OBJECT]);
    shard.assert_sql(&format!(
        "UPDATE game_gossip_condition SET value_3 = {PLAYER} WHERE condition_id = {ALL}"
    ));
    insert_condition(
        &shard,
        GIVER,
        ConditionKind::NearbyCreature,
        [SCENARIO_QUESTGIVER_ENTRY, 5],
    );
    insert_condition(&shard, OBJECT, ConditionKind::NearbyGameObject, [ENTRY, 5]);
    insert_condition(&shard, PLAYER, ConditionKind::NearbyPlayer, [0, 5]);
    shard.assert_sql(&format!(
        "UPDATE game_quest_template SET condition_id = {ALL} WHERE entry = {SCENARIO_QUEST}"
    ));
    shard.assert_call(
        "debug_spawn_gameobject",
        &[
            &ENTRY.to_string(),
            "3",
            "0",
            "0",
            "0",
            "100",
            "100",
            "110",
            "0",
            "0",
            "0",
            "0",
        ],
    );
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
    let other = provision_second(&shard, 1);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET map_id = 0, x = 100, y = 100, z = 100 WHERE guid = {other}"
    ));
    accept().expect_err("the object is too high");
    shard.assert_sql(&format!(
        "UPDATE game_gameobject SET z = 105 WHERE template_entry = {ENTRY}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET instance_id = 1 WHERE guid = {other}"
    ));
    accept().expect_err("the Character cannot count itself or a player in another instance");
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET instance_id = 0, dead = true WHERE guid = {other}"
    ));
    accept().expect_err("the only other player is dead");
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET dead = false WHERE guid = {other}"
    ));
    accept().expect("all three searches now match");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn creature_group_conditions_use_the_original_leader_and_only_living_peers_in_this_instance() {
    use lyracore_shared::guid::creature;

    const MEMBER: u32 = 54054;
    const DEAD: u32 = 302;
    let shard = realm("condition-creature-group");
    let vendor = spawn_beside(&shard, SCENARIO_VENDOR_ENTRY);
    let leader = spawn_beside(&shard, SCENARIO_QUESTGIVER_ENTRY);
    let other_copy = spawn_beside(&shard, SCENARIO_QUESTGIVER_ENTRY);
    let leader_source = creature(SCENARIO_QUESTGIVER_ENTRY, 54054);
    let vendor_source = creature(SCENARIO_VENDOR_ENTRY, 54055);
    for (guid, source) in [
        (vendor, vendor_source),
        (leader, leader_source),
        (other_copy, leader_source),
    ] {
        shard.assert_sql(&format!(
            "UPDATE game_creature_spawn SET source_guid = {source} WHERE guid = {guid}"
        ));
    }
    for table in ["game_creature_spawn", "game_world_entity"] {
        shard.assert_sql(&format!(
            "UPDATE {table} SET instance_id = 2 WHERE guid = {other_copy}"
        ));
    }
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET money = 50000 WHERE guid = {CHARACTER}"
    ));
    insert_condition(
        &shard,
        MEMBER,
        ConditionKind::CreatureGroupMember,
        [54054, 0],
    );
    insert_condition(&shard, DEAD, ConditionKind::CreatureGroupDead, [0, 0]);
    let check = |condition: u32, expected: bool| {
        shard.assert_sql(&format!(
            "UPDATE game_npc_vendor SET condition_id = {condition} \
             WHERE creature_entry = {SCENARIO_VENDOR_ENTRY} AND item_entry = {FIXTURE_JERKY}"
        ));
        let purchase = outcome(
            &shard,
            "debug_buy_item",
            &[
                &CHARACTER.to_string(),
                &vendor.to_string(),
                &FIXTURE_JERKY.to_string(),
                "1",
            ],
        );
        if expected {
            purchase.expect("the offer is visible");
        } else {
            let error = purchase.expect_err("the offer is hidden");
            assert!(error.contains("vendor does not sell that item"), "{error}");
        }
    };
    check(MEMBER, false);
    check(DEAD, true);
    for source in [leader_source, vendor_source] {
        shard.insert_row(
            "game_creature_formation",
            &[
                ("source_guid", &source),
                ("leader_guid", &leader_source),
                ("options", &0u32),
            ],
        );
    }
    check(MEMBER, true);
    check(DEAD, false);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET dead = true WHERE guid = {leader}"
    ));
    check(DEAD, true);
    check(MEMBER, true);
}

fn named_trigger(shard: &Standalone, trigger: u32, [x, y, z]: [f32; 3]) {
    shard.insert_row(
        "game_area_trigger",
        &[
            ("id", &trigger),
            ("x", &x),
            ("y", &y),
            ("z", &z),
            ("radius", &5),
        ],
    );
}

fn trigger_creature(shard: &Standalone, entry: u32) {
    shard.insert_row(
        "game_creature_template",
        &[
            ("entry", &entry),
            ("name", &"Trigger creature"),
            ("level", &5),
            ("max_level", &5),
            ("health", &100),
            ("max_level_health", &100),
            ("scale", &1),
            ("base_attack_time_ms", &2000),
            ("faction_template", &35),
            ("unit_flags", &256),
        ],
    );
}

fn trigger_quest(shard: &Standalone, quest: u32, incomplete: bool) {
    shard.insert_row(
        "game_quest_template",
        &[
            ("entry", &quest),
            ("quest_level", &10),
            ("title", &"Trigger quest"),
        ],
    );
    if incomplete {
        shard.insert_row(
            "game_quest_objective",
            &[
                ("id", &quest),
                ("quest_entry", &quest),
                ("target_entry", &TEST_WOLF_ENTRY),
                ("required_count", &1),
            ],
        );
    }
    shard.assert_call("debug_grant_quest", &["1", &quest.to_string()]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn scent_triggers_check_for_a_living_mate_before_taking_their_own_minute() {
    let shard = realm("trigger-scent");
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    trigger_creature(&shard, 9683);
    let player = &shard.query_rows("SELECT x,y,z FROM game_world_entity WHERE guid = 1")[0];
    let pose = ["x", "y", "z"].map(|axis| support::number::<f32>(player, axis));
    for id in [1726, 1766] {
        named_trigger(&shard, id, pose);
    }
    let enter = |trigger| shard.assert_call("debug_enter_areatrigger", &["1", trigger]);
    let count = || {
        shard
            .query_rows("SELECT guid FROM game_world_entity WHERE entry = 9683")
            .len()
    };
    enter("1726");
    assert_eq!(count(), 0);
    trigger_quest(&shard, 4291, true);
    enter("1726");
    assert_eq!(count(), 1);
    enter("1766");
    assert_eq!(count(), 1, "a nearby mate stops a second summon");
    shard.assert_sql("UPDATE game_world_entity SET x = 7000 WHERE entry = 9683");
    enter("1766");
    assert_eq!(count(), 2, "a blocked trigger did not consume its timer");
    shard.assert_sql("UPDATE game_world_entity SET x = 7000 WHERE entry = 9683");
    shard.assert_call("debug_advance_roll_batch", &["1200"]);
    enter("1726");
    assert_eq!(count(), 2, "the exact expiry second is still blocked");
    shard.assert_call("debug_advance_roll_batch", &["20"]);
    enter("1726");
    assert_eq!(count(), 3);
    let timers = shard.query_rows(
        "SELECT creature_guid FROM game_creature_ai_summon_expiry WHERE lifetime_ms = 120000",
    );
    assert_eq!(timers.len(), 3);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn twilight_grove_reuses_the_corrupter_and_whispers_to_the_entrant_each_time() {
    let shard = realm("trigger-grove");
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    trigger_creature(&shard, 15625);
    named_trigger(&shard, 4017, [-10335.9, -489.051, 50.6233]);
    shard.assert_call(
        "debug_teleport",
        &["1", "0", "-10335.9", "-489.051", "50.6233", "0"],
    );
    trigger_quest(&shard, 8735, true);
    let speech = support::subscribe_with_fence(&shard, &["SELECT * FROM game_chat_event_live"]);
    for _ in 0..2 {
        shard.assert_call("debug_enter_areatrigger", &["1", "4017"]);
    }
    let creatures = shard.query_rows("SELECT guid FROM game_world_entity WHERE entry = 15625");
    assert_eq!(creatures.len(), 1);
    support::fence_subscription(&shard, &speech);
    let lines: Vec<_> = support::event_rows(&speech, "game_chat_event_live")
        .into_iter()
        .filter(|line| line["sender_guid"] == creatures[0]["guid"])
        .collect();
    assert_eq!(lines.len(), 2);
    for line in lines {
        assert_eq!(line["target_guid"], "1");
        assert_eq!(
            support::number::<u8>(&line, "chat_type"),
            lyracore_shared::chat::broadcast_chat::CREATURE_WHISPER
        );
        assert_eq!(
            line["message"],
            "Come, Tester. See what the Nightmare brings..."
        );
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn zumrah_becomes_hostile_and_speaks_only_once() {
    let shard = realm("trigger-zumrah");
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    trigger_creature(&shard, 7271);
    named_trigger(&shard, 962, [0.0; 3]);
    let doctor = spawn_beside(&shard, 7271);
    let speech = support::subscribe_with_fence(&shard, &["SELECT * FROM game_chat_event_live"]);
    for _ in 0..2 {
        shard.assert_call("debug_enter_areatrigger", &["1", "962"]);
    }
    let row = &shard.query_rows(&format!(
        "SELECT unit_flags,faction_template FROM game_world_entity WHERE guid = {doctor}"
    ))[0];
    assert_eq!(support::number::<u32>(row, "unit_flags") & 256, 0);
    assert_eq!(row["faction_template"], "37");
    support::fence_subscription(&shard, &speech);
    assert_eq!(
        support::event_rows(&speech, "game_chat_event_live")
            .iter()
            .filter(|line| support::number::<u64>(line, "sender_guid") == doctor)
            .count(),
        1
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn the_ancients_require_a_hunter_and_the_leaf_and_hastat_prevents_a_second_trio() {
    let shard = realm("trigger-irontree");
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    for entry in 14524..=14526 {
        trigger_creature(&shard, entry);
    }
    named_trigger(&shard, 3587, [6245.91, -1165.98, 366.325]);
    shard.assert_call(
        "debug_teleport",
        &["1", "1", "6245.91", "-1165.98", "366.325", "0"],
    );
    trigger_quest(&shard, 7632, false);
    let enter = || shard.assert_call("debug_enter_areatrigger", &["1", "3587"]);
    let trio = || {
        shard.query_rows(
            "SELECT guid FROM game_world_entity WHERE entry >= 14524 AND entry <= 14526",
        )
    };
    enter();
    assert!(trio().is_empty());
    shard.assert_sql("UPDATE game_world_entity SET unit_bytes_0 = 769 WHERE guid = 1");
    enter();
    enter();
    assert_eq!(trio().len(), 3);
    let timers = shard.query_rows(
        "SELECT creature_guid FROM game_creature_ai_summon_expiry WHERE lifetime_ms = 600000",
    );
    assert_eq!(timers.len(), 3);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn malfurion_appears_once_after_the_charge_is_rewarded_and_before_eranikus_is_taken() {
    let shard = realm("trigger-malfurion");
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    trigger_creature(&shard, 15362);
    let player = &shard.query_rows("SELECT x,y,z FROM game_world_entity WHERE guid = 1")[0];
    let pose = ["x", "y", "z"].map(|axis| support::number::<f32>(player, axis));
    named_trigger(&shard, 4016, pose);
    trigger_quest(&shard, 8555, false);
    let enter = || shard.assert_call("debug_enter_areatrigger", &["1", "4016"]);
    let spawns = || shard.query_rows("SELECT y FROM game_world_entity WHERE entry = 15362");
    enter();
    assert!(spawns().is_empty());
    shard.assert_sql("UPDATE game_character_quest SET rewarded = true WHERE quest_entry = 8555");
    enter();
    enter();
    assert_eq!(spawns().len(), 1);
    assert_eq!(support::number::<f32>(&spawns()[0], "y"), pose[1] - 15.0);
    shard.assert_sql("UPDATE game_world_entity SET x = 7000 WHERE entry = 15362");
    trigger_quest(&shard, 8733, true);
    enter();
    assert_eq!(spawns().len(), 1);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn the_beast_attacks_the_first_entrant_and_keeps_its_victim() {
    let shard = realm("trigger-beast");
    let visitor = provision_second(&shard, 1);
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    trigger_creature(&shard, 10430);
    named_trigger(&shard, 2066, [0.0; 3]);
    let beast = spawn_beside(&shard, 10430);
    for player in [CHARACTER, visitor] {
        shard.assert_call("debug_enter_areatrigger", &[&player.to_string(), "2066"]);
        let victim = &shard.query_rows(&format!(
            "SELECT target_guid FROM game_melee_attack WHERE attacker_guid = {beast}"
        ))[0];
        assert_eq!(support::number::<u64>(victim, "target_guid"), CHARACTER);
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn sartura_engages_the_zone_on_a_living_non_gm_visit() {
    let shard = realm("trigger-sartura");
    let visitor = provision_second(&shard, 1);
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    trigger_creature(&shard, 15516);
    named_trigger(&shard, 4052, [0.0; 3]);
    let boss = spawn_beside(&shard, 15516);
    shard.assert_sql(&format!("UPDATE game_world_entity SET map_id = 531, instance_id = 17, faction_template = 14, unit_flags = 0 WHERE guid = {boss}"));
    for guid in [CHARACTER, visitor] {
        shard.assert_sql(&format!("UPDATE game_world_entity SET map_id = 531, instance_id = 17, godmode = false WHERE guid = {guid}"));
    }
    let enter = || shard.assert_call("debug_enter_areatrigger", &["1", "4052"]);
    let targets = || {
        shard.query_rows(&format!(
            "SELECT source_guid FROM game_threat WHERE creature_guid = {boss}"
        ))
    };
    shard.assert_call("set_gm_level", &["\"Tester\"", "3"]);
    enter();
    assert!(targets().is_empty());
    shard.assert_call("set_gm_level", &["\"Tester\"", "0"]);
    enter();
    let targets = targets();
    for guid in [CHARACTER, visitor] {
        assert!(targets
            .iter()
            .any(|row| support::number::<u64>(row, "source_guid") == guid));
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn excavation_credit_precedes_the_ambush_and_saean_attacks_miran() {
    let shard = realm("trigger-excavation");
    let visitor = provision_second(&shard, 1).to_string();
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    named_trigger(&shard, 171, [-5759.0, -3441.0, 305.0]);
    for player in ["1", visitor.as_str()] {
        shard.assert_call(
            "debug_teleport",
            &[player, "0", "-5759", "-3441", "305", "0"],
        );
    }
    trigger_quest(&shard, 273, false);
    shard.assert_call("debug_enter_areatrigger", &["1", "171"]);
    assert_eq!(
        shard.query_rows(
            "SELECT character_guid FROM game_character_quest_event_credit WHERE quest_entry = 273"
        )[0]["character_guid"],
        "1"
    );
    for entry in [2057, 1379, 1380, 1981] {
        trigger_creature(&shard, entry);
    }
    spawn_beside(&shard, 2057);
    let miran = spawn_beside(&shard, 1379);
    let saean = spawn_beside(&shard, 1380);
    let ambushers = || shard.query_rows("SELECT guid FROM game_world_entity WHERE entry = 1981");
    shard.assert_call("debug_enter_areatrigger", &["1", "171"]);
    assert!(
        ambushers().is_empty(),
        "a completed quest cannot start the ambush"
    );
    shard.assert_call("debug_grant_quest", &[&visitor, "273"]);
    shard.assert_call("debug_enter_areatrigger", &[&visitor, "171"]);
    assert_eq!(ambushers().len(), 2);
    assert_eq!(
        shard.query_rows(&format!(
            "SELECT faction_template FROM game_world_entity WHERE guid = {saean}"
        ))[0]["faction_template"],
        "54"
    );
    assert_eq!(
        shard.query_rows(&format!(
            "SELECT target_guid FROM game_melee_attack WHERE attacker_guid = {saean}"
        ))[0]["target_guid"],
        miran.to_string()
    );
    let summons = shard.query_rows(&format!(
        "SELECT creature_guid FROM game_creature_ai_summon_origin WHERE summoner_guid = {saean}"
    ));
    assert_eq!(summons.len(), 2);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn escorting_miran_prevents_the_excavation_ambush_but_keeps_credit() {
    let shard = realm("trigger-miran");
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    named_trigger(&shard, 171, [-5759.0, -3441.0, 305.0]);
    shard.assert_call("debug_teleport", &["1", "0", "-5759", "-3441", "305", "0"]);
    trigger_quest(&shard, 273, false);
    for entry in [2057, 1379, 1380, 1981] {
        trigger_creature(&shard, entry);
    }
    spawn_beside(&shard, 2057);
    let miran = spawn_beside(&shard, 1379);
    let saean = spawn_beside(&shard, 1380);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET npc_flags = {} WHERE guid = {miran}",
        lyracore_shared::constants::npc_flags::QUESTGIVER
    ));
    shard.insert_row(
        "game_quest_template",
        &[
            ("entry", &309),
            ("quest_level", &15),
            ("title", &"Protecting the Shipment"),
        ],
    );
    shard.insert_row(
        "game_creature_quest",
        &[
            ("id", &309),
            ("creature_entry", &1379),
            ("quest_entry", &309),
        ],
    );
    shard.assert_call("debug_accept_quest", &["1", &miran.to_string(), "309"]);
    assert_eq!(
        shard.query_rows(&format!(
            "SELECT quest FROM game_ignatz_escort WHERE actor = {miran}"
        ))[0]["quest"],
        "309"
    );
    shard.assert_call("debug_enter_areatrigger", &["1", "171"]);
    assert_eq!(
        shard.query_rows(
            "SELECT character_guid FROM game_character_quest_event_credit WHERE quest_entry = 273"
        )[0]["character_guid"],
        "1"
    );
    assert!(shard
        .query_rows("SELECT guid FROM game_world_entity WHERE entry = 1981")
        .is_empty());
    assert_eq!(
        shard.query_rows(&format!(
            "SELECT faction_template FROM game_world_entity WHERE guid = {saean}"
        ))[0]["faction_template"],
        "35"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn sentry_point_extends_the_waiting_mages_visit_only_for_a_new_quest_entrant() {
    let shard = realm("trigger-sentry");
    let visitor = provision_second(&shard, 1).to_string();
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    trigger_creature(&shard, 4967);
    named_trigger(&shard, 1667, [-3477.0, -4107.0, 17.0]);
    for player in ["1", visitor.as_str()] {
        shard.assert_call(
            "debug_teleport",
            &[player, "0", "-3477", "-4107", "17", "0"],
        );
    }
    trigger_quest(&shard, 1265, false);
    let enter = |player: &str| shard.assert_call("debug_enter_areatrigger", &[player, "1667"]);
    let mages =
        || shard.query_rows("SELECT guid,unit_flags FROM game_world_entity WHERE entry = 4967");
    enter(&visitor);
    assert!(mages().is_empty());
    enter("1");
    let mage = &mages()[0];
    assert_eq!(support::number::<u32>(mage, "unit_flags") & 0x280, 0x280);
    let remaining = || {
        let timer = &shard.query_rows(&format!(
            "SELECT remaining_ms FROM game_creature_ai_summon_expiry WHERE creature_guid = {}",
            mage["guid"]
        ))[0];
        support::number::<u32>(timer, "remaining_ms")
    };
    assert_eq!(remaining(), 65_000);
    shard.assert_call("debug_advance_roll_batch", &["400"]);
    enter("1");
    assert_ne!(remaining(), 62_000);
    shard.assert_call("debug_grant_quest", &[&visitor, "1265"]);
    enter(&visitor);
    assert_eq!(mages().len(), 1);
    assert_eq!(remaining(), 62_000);
    let credits = shard.query_rows(
        "SELECT character_guid FROM game_character_quest_event_credit WHERE quest_entry = 1265",
    );
    assert_eq!(credits.len(), 2);
}

fn summon_spell(shard: &Standalone, spell: u32, entry: u32, kind: u8) {
    use lyracore_shared::spell::taxonomy::{P_ENTRY, T_SELF};
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &spell),
            ("name", &"Summon companion"),
            ("spell_level", &1),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            (
                "id",
                &lyracore_package_delta::packed_spell_effect_id(spell, 0),
            ),
            ("spell_id", &spell),
            ("kind", &kind),
            ("target", &T_SELF),
            ("p_0", &entry),
            ("p_0_kind", &P_ENTRY),
        ],
    );
}

fn orphan_whistle(shard: &Standalone, item: u32, spell: u32, orphan: u32) -> String {
    use lyracore_shared::spell::taxonomy::E_SUMMON_CRITTER;
    trigger_creature(shard, orphan);
    summon_spell(shard, spell, orphan, E_SUMMON_CRITTER);
    shard.insert_row(
        "game_item_template",
        &[
            ("entry", &item),
            ("name", &"Orphan Whistle"),
            ("max_stack", &1),
            ("spellid_1", &spell),
        ],
    );
    shard.assert_call("debug_grant_item", &["1", &item.to_string(), "1"]);
    shard.query_rows(&format!(
        "SELECT slot FROM game_item_instance WHERE owner_guid = 1 AND entry = {item}"
    ))[0]["slot"]
        .clone()
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn cupids_dart_checks_the_targets_mini_pet_and_leaves_guardians_alone() {
    use lyracore_shared::spell::taxonomy::{
        E_SCRIPTED, E_SUMMON_CRITTER, E_SUMMON_GUARDIANS, T_TARGET_ANY,
    };
    let shard = realm("cupids-dart");
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    let recipient = provision_second(&shard, 1).to_string();
    for player in ["1", recipient.as_str()] {
        shard.assert_call("debug_teleport", &[player, "0", "10", "20", "30", "0"]);
    }
    let whistle = orphan_whistle(&shard, 18598, 23013, 14305);
    shard.assert_call("debug_use_item", &["1", &whistle]);
    trigger_creature(&shard, 16085);
    summon_spell(&shard, 27570, 16085, E_SUMMON_CRITTER);
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &27662),
            ("name", &"Throw Cupid's Dart"),
            ("range_yd", &30),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            (
                "id",
                &lyracore_package_delta::packed_spell_effect_id(27662, 0),
            ),
            ("spell_id", &27662),
            ("kind", &E_SCRIPTED),
            ("target", &T_TARGET_ANY),
        ],
    );

    trigger_creature(&shard, 9937);
    let rules =
        "993701,spawn,100,4294967295,once,all,ordinary,set-react-state:passive+command-state:stay";
    shard.assert_call(
        "import_creature_ai_definitions",
        &[
            &serde_json::to_string(&lyracore_shared::eventai::encode_definition(
                "entry:9937",
                rules,
            ))
            .unwrap(),
        ],
    );
    for spell in [15647, 16502] {
        summon_spell(&shard, spell, 9937, E_SUMMON_GUARDIANS);
        shard.assert_sql(&format!(
            "UPDATE game_spell SET duration_ms = 60000, max_duration_ms = 60000 WHERE spell_id = {spell}"
        ));
    }
    let cast = |from: &str, spell: &str, to: &str| {
        shard.assert_call("debug_force_cast_at", &[from, spell, to])
    };
    let owned = |owner: &str, entry: u32| {
        shard.query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE owner_guid = {owner} AND entry = {entry}"
        ))
    };
    cast(&recipient, "16502", &recipient);
    let kitten = owned(&recipient, 9937)[0]["guid"].clone();
    let staying = shard.query_rows(&format!(
        "SELECT creature_guid FROM game_creature_ai_state WHERE creature_guid = {kitten} AND guardian_stay = true"
    ));
    assert_eq!(staying.len(), 1);
    cast("1", "27662", &kitten);
    assert!(owned(&recipient, 16085).is_empty());
    for _ in 0..2 {
        cast("1", "27662", &recipient);
        assert_eq!(owned(&recipient, 16085).len(), 1);
        assert_eq!(owned(&recipient, 9937)[0]["guid"], kitten);
        assert_eq!(owned("1", 14305).len(), 1);
    }
    cast(&recipient, "27662", "1");
    assert_eq!(owned("1", 14305).len(), 1);
    cast(&recipient, "15647", &recipient);
    assert!(owned(&recipient, 9937).is_empty());
    assert_eq!(owned(&recipient, 16085).len(), 1);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn mini_pets_leave_on_death_map_change_and_logout() {
    let shard = realm("orphan-lifetime");
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    let slot = orphan_whistle(&shard, 18598, 23013, 14305);
    let count = || {
        shard
            .query_rows("SELECT guid FROM game_world_entity WHERE owner_guid = 1 AND entry = 14305")
            .len()
    };
    let summon = || {
        shard.assert_call("debug_use_item", &["1", &slot]);
        assert_eq!(count(), 1);
    };
    shard.assert_call("debug_teleport", &["1", "0", "0", "20", "30", "0"]);
    summon();
    shard.assert_call("debug_teleport", &["1", "0", "10", "20", "30", "0"]);
    shard.assert_call("debug_advance_roll_batch", &["80"]);
    assert_eq!(count(), 1);
    shard.assert_call("debug_teleport", &["1", "0", "210", "20", "30", "0"]);
    shard.assert_call("debug_advance_roll_batch", &["80"]);
    assert_eq!(count(), 0);
    summon();
    shard.assert_call("debug_teleport", &["1", "1", "10", "20", "30", "0"]);
    assert_eq!(count(), 0);
    summon();
    shard.assert_call("debug_set_health", &["1", "0"]);
    assert_eq!(count(), 0);
    shard.assert_call("debug_set_health", &["1", "100"]);
    summon();
    shard.assert_call("debug_logout_character", &["1"]);
    assert_eq!(count(), 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn only_the_entrants_matching_orphan_credits_each_sightseeing_quest() {
    let shard = realm("trigger-orphans");
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    let human = orphan_whistle(&shard, 18598, 23013, 14305);
    let orc = orphan_whistle(&shard, 18597, 23012, 14444);
    // Neither a combat pet nor an arbitrary owned creature may stand in for the mini-pet.
    summon_spell(
        &shard,
        931002,
        14305,
        lyracore_shared::spell::taxonomy::E_SUMMON_PET,
    );
    shard.assert_call("debug_force_cast_at", &["1", "931002", "1"]);
    let guid = spawn_beside(&shard, 14444);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET owner_guid = 1 WHERE guid = {guid}"
    ));
    let whistle = |slot: &str| shard.assert_call("debug_use_item", &["1", slot]);
    let owned = || {
        shard
            .query_rows("SELECT guid FROM game_world_entity WHERE owner_guid = 1")
            .len()
    };
    let before = owned();
    assert_eq!(before, 2);
    for (id, orphan, quest) in [
        (3546, 14305, 1479),
        (3547, 14444, 1800),
        (3548, 14305, 1558),
        (3549, 14444, 911),
        (3550, 14444, 910),
        (3552, 14305, 1687),
    ] {
        named_trigger(&shard, id, [0.0; 3]);
        trigger_quest(&shard, quest, false);
        let enter = || shard.assert_call("debug_enter_areatrigger", &["1", &id.to_string()]);
        let credits = || {
            shard.query_rows(&format!("SELECT character_guid FROM game_character_quest_event_credit WHERE quest_entry = {quest}"))
        };
        let (matching, other) = if orphan == 14305 {
            (&human, &orc)
        } else {
            (&orc, &human)
        };
        enter();
        assert!(credits().is_empty(), "mere ownership credited {id}");
        whistle(other);
        enter();
        assert!(credits().is_empty(), "wrong mini-pet credited {id}");
        whistle(matching);
        assert_eq!(owned(), before + 1, "replacement left two mini-pets");
        enter();
        enter();
        assert_eq!(credits().len(), 1);
        assert_eq!(credits()[0]["character_guid"], "1");
        whistle(matching);
        assert_eq!(owned(), before, "repeating the whistle must dismiss");
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn murkdeep_joins_the_last_wave_only_while_the_entrant_stays_by_the_fire() {
    let shard = realm("trigger-murkdeep");
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    for entry in [2202, 2205, 2206, 10323] {
        trigger_creature(&shard, entry);
    }
    named_trigger(&shard, 1966, [4988.97, 547.002, 5.37929]);
    let move_to = |x: &str| shard.assert_call("debug_teleport", &["1", "0", x, "547", "5", "0"]);
    move_to("4989");
    shard.assert_call("debug_register_aoi_viewer", &["1"]);
    shard.assert_call(
        "debug_spawn_gameobject",
        &[
            "61927", "5", "0", "0", "0", "4988.28", "547.688", "5.11441", "0", "0", "0", "0",
        ],
    );
    let enter = || shard.assert_call("debug_enter_areatrigger", &["1", "1966"]);
    let tick = |ticks: &str| shard.assert_call("debug_advance_roll_batch", &[ticks]);
    let count = |entry: u32| {
        shard
            .query_rows(&format!(
                "SELECT guid FROM game_world_entity WHERE entry = {entry}"
            ))
            .len()
    };
    enter();
    tick("20");
    assert_eq!(count(2202), 0);
    trigger_quest(&shard, 4740, true);
    enter();
    assert_eq!(count(10323), 1);
    move_to("5100");
    tick("20");
    assert_eq!(count(2202), 0);
    assert_eq!(count(10323), 1);
    tick("20");
    assert_eq!(count(10323), 0);
    move_to("4989");
    enter();
    enter();
    let bosses =
        || shard.query_rows("SELECT guid,unit_flags FROM game_world_entity WHERE entry = 10323");
    let hidden = bosses();
    assert_eq!(hidden.len(), 1);
    let boss = &hidden[0]["guid"];
    let grant = format!(
        "SELECT id FROM game_aoi_grant WHERE viewer_guid = 1 AND layer = 0 AND entity_guid = {boss}"
    );
    let summons = format!(
        "SELECT creature_guid FROM game_creature_ai_summon_origin WHERE summoner_guid = {boss}"
    );
    let attack = format!(
        "SELECT target_guid FROM game_melee_attack WHERE attacker_guid = {boss} AND target_guid = 1"
    );
    let visible = || !shard.query_rows(&grant).is_empty();
    let children = || shard.query_rows(&summons).len();
    let active = format!(
        "SELECT creature_guid FROM game_creature_ai_state WHERE creature_guid = {boss} AND active_object = true"
    );
    assert_eq!(shard.query_rows(&active).len(), 1);
    assert_eq!(
        support::number::<u32>(&hidden[0], "unit_flags") & 0x300,
        0x300
    );
    assert!(!visible());
    shard.assert_sql(
        "UPDATE game_world_entity SET health = 100000, max_health = 100000 WHERE guid = 1",
    );
    tick("20");
    assert_eq!(count(2202), 0);
    tick("10");
    assert_eq!(count(2202), 3);
    assert_eq!(count(2205), 0);
    assert_eq!(children(), 3);
    enter();
    tick("610");
    assert_eq!(count(2205), 2);
    assert_eq!(children(), 5);
    assert!(shard.query_rows(&attack).is_empty());
    assert!(!visible());
    tick("610");
    assert_eq!(count(2206), 1);
    assert_eq!(children(), 6);
    let revealed = bosses();
    assert_eq!(revealed.len(), 1);
    assert_eq!(&revealed[0]["guid"], boss);
    assert_eq!(
        support::number::<u32>(&revealed[0], "unit_flags") & 0x300,
        0
    );
    assert!(visible());
    assert_eq!(shard.query_rows(&attack).len(), 1);
    enter();
    tick("20");
    assert_eq!(count(2202), 3);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn sentry_point_reveals_the_replacement_three_seconds_after_entry_during_departure() {
    let shard = realm("trigger-replacement");
    let visitor = provision_second(&shard, 1).to_string();
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    trigger_creature(&shard, 4967);
    named_trigger(&shard, 1667, [-3477.0, -4107.0, 17.0]);
    trigger_quest(&shard, 1265, false);
    for player in ["1", visitor.as_str()] {
        shard.assert_call(
            "debug_teleport",
            &[player, "0", "-3477", "-4107", "17", "0"],
        );
    }
    shard.assert_call("debug_grant_quest", &[&visitor, "1265"]);
    let mages = || shard.query_rows("SELECT guid FROM game_world_entity WHERE entry = 4967");
    shard.assert_call("debug_enter_areatrigger", &["1", "1667"]);
    shard.assert_call("debug_advance_roll_batch", &["1280"]);
    assert_eq!(mages().len(), 1);
    shard.assert_call("debug_enter_areatrigger", &[&visitor, "1667"]);
    assert_eq!(mages().len(), 1);
    shard.assert_call("debug_advance_roll_batch", &["59"]);
    assert!(mages().is_empty());
    shard.assert_call("debug_advance_roll_batch", &["1"]);
    assert_eq!(mages().len(), 1);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn sentry_point_guards_salute_three_seconds_into_the_visit() {
    let shard = realm("trigger-salute");
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    for entry in [4967, 5085] {
        trigger_creature(&shard, entry);
    }
    named_trigger(&shard, 1667, [-3477.0, -4107.0, 17.0]);
    shard.assert_call("debug_teleport", &["1", "0", "-3477", "-4107", "17", "0"]);
    let guard = spawn_beside(&shard, 5085);
    shard.assert_call("debug_spawn_at_feet", &["1", "5085", "25.0"]);
    trigger_quest(&shard, 1265, false);
    let events = support::subscribe_with_fence(&shard, &["SELECT * FROM game_emote_event_live"]);
    shard.assert_call("debug_enter_areatrigger", &["1", "1667"]);
    shard.assert_call("debug_advance_roll_batch", &["60"]);
    support::fence_subscription(&shard, &events);
    let salutes: Vec<_> = support::event_rows(&events, "game_emote_event_live")
        .into_iter()
        .filter(|row| row["emote_anim"] == "66")
        .collect();
    assert_eq!(salutes.len(), 1);
    assert_eq!(salutes[0]["sender_guid"], guard.to_string());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_instance_chest_checks_loot_against_its_original_spawn() {
    use lyracore_package_delta::packed_gameobject_spawn_guid;
    let shard = realm("condition-chest-copy");
    let copy = packed_gameobject_spawn_guid(931_080);
    let source = packed_gameobject_spawn_guid(931_081);
    shard.assert_call(
        "debug_spawn_gameobject",
        &[
            "931080", "3", "0", "0", "36", "100", "100", "100", "931082", "0", "0", "0",
        ],
    );
    shard.assert_sql(&format!(
        "UPDATE game_gameobject SET instance_id = 7 WHERE guid = {copy}"
    ));
    shard.assert_sql(
        "UPDATE game_world_entity SET map_id = 36, instance_id = 7, x = 100, y = 100, z = 100 WHERE guid = 1",
    );
    shard.insert_row(
        "game_gameobject_copy",
        &[
            ("guid", &copy),
            ("source_guid", &source),
            ("instance_id", &7u64),
        ],
    );
    for (id, item, spawn) in [
        (931_083u32, FIXTURE_JERKY, 931_081),
        (931_084, FIXTURE_BLADE, 931_080),
    ] {
        insert_condition(&shard, id, ConditionKind::SpawnGuid, [spawn, 0]);
        shard.insert_row(
            "game_gameobject_loot",
            &[
                ("id", &u64::from(id)),
                ("loot_id", &931_082u32),
                ("item_entry", &item),
                ("chance_bp", &10_000u32),
                ("count", &1u32),
                ("condition_id", &id),
            ],
        );
    }
    shard.assert_call("debug_use_gameobject", &["1", &copy.to_string()]);
    let take = |item| {
        let slot = shard.query_rows(&format!(
            "SELECT slot FROM game_corpse_loot WHERE corpse_guid = {copy} AND item_entry = {item}"
        ))[0]["slot"]
            .clone();
        outcome(&shard, "debug_take_loot", &["1", &copy.to_string(), &slot])
    };
    take(FIXTURE_BLADE).expect_err("the copy guid is not a spawn");
    take(FIXTURE_JERKY).expect("the source spawn matches");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_quest_checks_the_local_object_copy_by_original_spawn_and_projected_flags() {
    use lyracore_shared::{condition::flag, guid};
    const ENTRY: u32 = 931_180;
    const SPAWN: u32 = 931_181;
    const FITS: u32 = 931_182;
    const BOTH: u32 = 931_183;
    const FLAGS: u32 = 931_184;
    const ORIGINAL: u32 = 931_185;
    let shard = realm("condition-object-copy");
    let giver = spawn_beside(&shard, SCENARIO_QUESTGIVER_ENTRY);
    for guid in [CHARACTER, giver] {
        shard.assert_sql(&format!(
            "UPDATE game_world_entity SET map_id = 0, instance_id = 7 WHERE guid = {guid}"
        ));
    }
    shard.assert_call(
        "debug_spawn_gameobject",
        &[
            &ENTRY.to_string(),
            "3",
            "0",
            "0",
            "0",
            "100",
            "100",
            "100",
            "0",
            "0",
            "0",
            "0",
        ],
    );
    let copy = support::number::<u64>(
        &shard.query_rows(&format!(
            "SELECT guid FROM game_gameobject WHERE template_entry = {ENTRY}"
        ))[0],
        "guid",
    );
    shard.assert_sql(&format!(
        "UPDATE game_gameobject SET instance_id = 7 WHERE guid = {copy}"
    ));
    insert_condition(&shard, FITS, ConditionKind::ObjectFits, [SPAWN, BOTH]);
    insert_condition(&shard, BOTH, ConditionKind::All, [FLAGS, ORIGINAL]);
    insert_condition(&shard, FLAGS, ConditionKind::HasFlag, [9, 16]);
    insert_condition(&shard, ORIGINAL, ConditionKind::SpawnGuid, [SPAWN, 0]);
    for id in [FLAGS, ORIGINAL] {
        shard.assert_sql(&format!(
            "UPDATE game_gossip_condition SET flags = {} WHERE condition_id = {id}",
            flag::SWAP_TARGETS
        ));
    }
    shard.assert_sql(&format!(
        "UPDATE game_quest_template SET condition_id = {FITS} WHERE entry = {SCENARIO_QUEST}"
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
    let source = guid::compose(guid::GAMEOBJECT, u64::from(SPAWN));
    shard.insert_row(
        "game_gameobject_copy",
        &[
            ("guid", &copy),
            ("source_guid", &source),
            ("instance_id", &8u64),
        ],
    );
    shard.assert_sql(&format!(
        "UPDATE game_gameobject_template SET flags = 16 WHERE entry = {ENTRY}"
    ));
    accept().expect_err("a different instance owns the mapping");
    shard.assert_sql(&format!(
        "UPDATE game_gameobject_copy SET instance_id = 7 WHERE guid = {copy}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_gameobject_template SET flags = 0 WHERE entry = {ENTRY}"
    ));
    accept().expect_err("the local copy lacks the flag");
    shard.assert_sql(&format!(
        "UPDATE game_gameobject_template SET flags = 16 WHERE entry = {ENTRY}"
    ));
    accept().expect("the local copy has both the authored spawn id and the flag");
}
