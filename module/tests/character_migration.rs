#![recursion_limit = "256"]

mod support;

use lyracore_package_delta::fixture_ids::TEST_WOLF_ENTRY;
use serde_json::{json, Value};
use support::{actor, Standalone};

const AREA_BIT: u32 = 37;
const FACTION: u32 = 5_099_400;
const FACTION_BASE: i32 = 100;
// Slot 1 admits only Orcs, so the migrated Human takes slot 2's base.
const ORC_RACE_MASK: u32 = 2;
const SKILL: u32 = 5_099_500;
const TAXI_CLIENT_NODE: u32 = 300;
const TALENT: u32 = 5_099_100;
const ACTIVE_QUEST: u32 = 5_099_200;
const REWARDED_QUEST: u32 = 5_099_201;

struct Catalogue {
    bag: u32,
    stack: u32,
    spell: u32,
    talent_spell: u32,
}

fn realm(name: &str) -> (Standalone, Catalogue) {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    if shard
        .query_rows("SELECT id FROM game_map WHERE id = 0")
        .is_empty()
    {
        shard.insert_row(
            "game_map",
            &[("id", &0), ("internal_name", &"Test"), ("name", &"Test")],
        );
    }
    shard.insert_row(
        "game_map",
        &[
            ("id", &5_099_036),
            ("internal_name", &"Dungeon"),
            ("name", &"Dungeon"),
            ("map_type", &1),
            ("player_limit", &5),
        ],
    );
    shard.insert_row(
        "game_area",
        &[
            ("id", &5_099_300),
            ("area_bit", &AREA_BIT),
            ("name", &"Migrated area"),
        ],
    );
    shard.insert_row(
        "game_faction",
        &[
            ("faction_id", &FACTION),
            ("reputation_index", &50),
            ("base_standing", &-42_000),
            ("base_race_mask_1", &ORC_RACE_MASK),
            ("base_standing_2", &FACTION_BASE),
        ],
    );
    shard.insert_row(
        "game_skill_line",
        &[("skill_line", &SKILL), ("name", &"Migrated skill")],
    );
    shard.insert_row(
        "game_taxi_node",
        &[
            ("id", &5_099_600),
            ("client_node_id", &TAXI_CLIENT_NODE),
            ("name", &"Migrated node"),
            ("mount_display_alliance", &1147),
        ],
    );
    for (quest, title) in [(ACTIVE_QUEST, "Active"), (REWARDED_QUEST, "Rewarded")] {
        shard.insert_row(
            "game_quest_template",
            &[
                ("entry", &quest),
                ("min_level", &1),
                ("quest_level", &10),
                ("title", &title),
            ],
        );
    }
    shard.insert_rows(
        "game_quest_objective",
        &[
            &[
                ("id", &5_099_201),
                ("quest_entry", &ACTIVE_QUEST),
                ("target_entry", &1),
                ("required_count", &3),
            ],
            &[
                ("id", &5_099_202),
                ("quest_entry", &ACTIVE_QUEST),
                ("obj_index", &1),
                ("kind", &1),
                ("target_entry", &1),
                ("required_count", &1),
            ],
        ],
    );

    let items = shard.query_rows("SELECT entry, max_stack FROM game_item_template");
    let entry = |pick: fn(u32) -> bool| -> u32 {
        items
            .iter()
            .find(|row| pick(row["max_stack"].parse().unwrap()))
            .map(|row| row["entry"].parse().unwrap())
            .expect("the seeded world has a matching Item")
    };
    let bag = entry(|stack| stack == 1);
    let stack = entry(|stack| stack >= 5);
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET container_slots = 6 WHERE entry = {bag}"
    ));
    let talent_spells: Vec<String> = shard
        .query_rows("SELECT spell_id FROM game_talent")
        .into_iter()
        .map(|row| row["spell_id"].clone())
        .collect();
    let spells: Vec<u32> = shard
        .query_rows("SELECT spell_id FROM game_spell")
        .iter()
        .filter(|row| !talent_spells.contains(&row["spell_id"]))
        .map(|row| row["spell_id"].parse().unwrap())
        .collect();
    let (spell, talent_spell) = (spells[0], spells[1]);
    shard.insert_row(
        "game_talent",
        &[
            ("talent_id", &TALENT),
            ("name", &"Migrated talent"),
            ("max_rank", &1),
            ("spell_id", &talent_spell),
        ],
    );
    (
        shard,
        Catalogue {
            bag,
            stack,
            spell,
            talent_spell,
        },
    )
}

fn account(salt_byte: u8) -> Value {
    json!({
        "username": "migrant",
        "salt": format!("{salt_byte:02x}").repeat(32),
        "verifier": "22".repeat(32),
        "banned": false,
    })
}

fn position(map_id: u32, x: f32) -> Value {
    json!({"map_id": map_id, "zone_id": 12, "x": x, "y": 20.0, "z": 30.0, "orientation": 1.5})
}

fn item(entry: u32, location: Value, stack_count: u32) -> Value {
    json!({
        "entry": entry,
        "location": location,
        "stack_count": stack_count,
        "durability": 0,
        "enchant_id": 0,
        "random_property_id": 0,
        "soulbound": true,
        "text": {"none": []},
        "unlocked": false,
        "gift": {"none": []},
    })
}

fn migration(catalogue: &Catalogue, source_guid: u64, name: &str) -> Value {
    json!({
        "source": "vmangos-main",
        "source_guid": source_guid,
        "account": account(0x11),
        "name": name,
        "race": 1, "class": 1, "gender": 0,
        "skin": 1, "face": 2, "hair_style": 3, "hair_color": 4, "facial_hair": 5,
        "level": 20,
        "xp": 1000,
        "money": 12345,
        "position": {"some": position(0, 10.0)},
        "home": position(0, 50.0),
        "played_total_secs": 3600,
        "played_level_secs": 600,
        "hidden_energy": 60,
        "rested_xp": 500,
        "logout_resting": true,
        "last_logout_secs": 1_700_000_000u64,
        "bank_bag_slots": 1,
        "watched_faction_index": 50,
        "items": [
            item(catalogue.bag, json!({"slot": 19}), 1),
            item(catalogue.stack, json!({"bag": {"bag_slot": 19, "slot": 3}}), 5),
            item(catalogue.bag, json!({"slot": 63}), 1),
            item(catalogue.stack, json!({"bag": {"bag_slot": 63, "slot": 0}}), 2),
        ],
        "spells": [catalogue.spell, catalogue.talent_spell],
        "skills": [{"skill_line": SKILL, "current": 40, "max_rank": 100}],
        "reputations": [{"faction_id": FACTION, "earned_standing": 250, "at_war": false, "inactive": true}],
        "actions": [{"button": 0, "action": catalogue.spell, "action_type": 0}],
        "quests": [
            {"quest_entry": REWARDED_QUEST, "rewarded": true, "log": {"some": {
                "event_credit": false,
                "failed": false,
                "deadline_secs": 1_700_000_000u64,
            }}},
            {"quest_entry": ACTIVE_QUEST, "rewarded": false, "log": {"some": {
                "event_credit": false,
                "failed": false,
                "deadline_secs": 1_700_000_000u64,
            }}},
        ],
        "explored_zones": [0, 1u32 << (AREA_BIT - 32)],
        "taxi_nodes": [TAXI_CLIENT_NODE],
        "hunter_pet": {"none": []},
        "hide_equipment_flags": 0x400,
        "pvp_flagged": true,
        "pvp_desired": false,
        "ammo_id": 2516,
        "action_bars": 3,
        "ticket": {"none":[]},
        "honor": {
            "rank_points": 4200.5, "highest_rank": 9, "standing": 14,
            "last_week_honorable_kills": 10, "last_week_honor": 821,
            "stored_honorable_kills": 50, "stored_dishonorable_kills": 3, "days": [],
        },
    })
}

fn migrate(shard: &Standalone, migration: &Value) -> std::process::Output {
    shard.call("migrate_character", &[&migration.to_string()])
}

fn guid_of(shard: &Standalone, name: &str) -> String {
    shard.query_rows(&format!(
        "SELECT guid FROM game_character WHERE name = '{name}'"
    ))[0]["guid"]
        .clone()
}

fn refusal(output: &std::process::Output) -> String {
    assert!(!output.status.success(), "the migration should be refused");
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_migrated_character_arrives_with_its_source_state() {
    let (shard, catalogue) = realm("character-migration-arrival");
    let mut plan = migration(&catalogue, 7, "Migrant");
    plan["ticket"] = json!({"some":{"category":7,"message":"Quest help","map_id":1,"x":1.0,"y":2.0,"z":3.0,"created_secs":100,"modified_secs":111,"completed":false,"response":"","comment":"checking","viewed":true,"escalation":3,"assigned_to":45}});
    let output = migrate(&shard, &plan);
    shard.assert_output_success(&output, "migrate_character");

    let accounts =
        shard.query_rows("SELECT id, banned FROM game_account WHERE username = 'MIGRANT'");
    assert_eq!(accounts.len(), 1);
    let character = &shard.query_rows("SELECT * FROM game_character WHERE name = 'Migrant'")[0];
    assert_eq!(character["account_id"], accounts[0]["id"]);
    assert_eq!(character["level"], "20");
    assert_eq!(character["hidden_energy"], "60");
    let ticket =
        &shard.query_rows("SELECT character_guid, modified_at_micros FROM game_gm_ticket")[0];
    assert_eq!(ticket["character_guid"], character["guid"]);
    assert_eq!(ticket["modified_at_micros"], "111000000");
    assert_eq!(
        shard.query_rows("SELECT status FROM game_gm_ticket_review")[0]["status"],
        "2"
    );
    assert_eq!(character["money"], "12345");
    assert_eq!(character["x"].parse::<f32>().unwrap(), 10.0);
    assert_eq!(character["home_x"], "50");
    assert_eq!(character["first_login"], "false");
    assert_eq!(
        character["hide_equipment_flags"], "1024",
        "the source Character kept its helm hidden and its cloak shown"
    );
    assert_eq!(
        (
            character["pvp_flagged"].as_str(),
            character["pvp_desired"].as_str()
        ),
        ("true", "false"),
        "the source Character kept its PvP Flag without PVP_DESIRED"
    );
    let guid = &character["guid"];
    let honor = &shard.query_rows(&format!(
        "SELECT rank_points, highest_rank, standing, stored_honorable_kills FROM game_character_honor WHERE character_guid = {guid}"
    ))[0];
    assert_eq!(honor["rank_points"].parse::<f32>().unwrap(), 4200.5);
    assert_eq!(honor["highest_rank"], "9");
    assert_eq!(honor["standing"], "14");
    assert_eq!(honor["stored_honorable_kills"], "50");

    let items = shard.query_rows(&format!(
        "SELECT entry, slot, bank_position, stack_count FROM game_item_instance WHERE owner_guid = {guid}"
    ));
    let at = |slot: &str, position: &str| {
        items
            .iter()
            .find(|row| row["slot"] == slot && row["bank_position"] == position)
            .unwrap_or_else(|| panic!("no Item in slot {slot}: {items:?}"))
    };
    assert_eq!(at("19", "0")["entry"], catalogue.bag.to_string());
    assert_eq!(at("123", "0")["stack_count"], "5");
    assert_eq!(at("63", "0")["entry"], catalogue.bag.to_string());
    assert_eq!(at("63", "1")["stack_count"], "2");
    assert_eq!(items.len(), 4);

    let spells = shard.query_rows(&format!(
        "SELECT spell_id FROM game_player_spell WHERE character_guid = {guid}"
    ));
    assert_eq!(spells.len(), 1);
    assert_eq!(spells[0]["spell_id"], catalogue.spell.to_string());
    let talents = shard.query_rows(&format!(
        "SELECT talent_id, rank FROM game_character_talent WHERE character_guid = {guid}"
    ));
    assert_eq!(talents.len(), 1);
    assert_eq!(talents[0]["talent_id"], TALENT.to_string());
    assert_eq!(
        shard.query_rows(&format!(
            "SELECT standing FROM game_player_reputation WHERE character_guid = {guid}"
        ))[0]["standing"],
        (FACTION_BASE + 250).to_string()
    );
    // The chosen ammunition, the action bar toggles and the inactive faction arrive in one row.
    let client_state = shard.query_rows(&format!(
        "SELECT ammo_id, action_bars FROM game_character_client_state WHERE character_guid = {guid}"
    ));
    assert_eq!(client_state.len(), 1);
    assert_eq!(client_state[0]["ammo_id"], "2516");
    assert_eq!(client_state[0]["action_bars"], "3");
    let quests = shard.query_rows(&format!(
        "SELECT quest_entry, rewarded, failed, deadline_micros, counts FROM game_character_quest WHERE character_guid = {guid}"
    ));
    let quest = |entry: u32| {
        quests
            .iter()
            .find(|row| row["quest_entry"] == entry.to_string())
            .expect("the quest arrived")
    };
    assert_eq!(quest(REWARDED_QUEST)["rewarded"], "true");
    // SQL text output prints a u32 array's elements with no separator.
    assert_eq!(quest(ACTIVE_QUEST)["counts"], "00");
    assert_eq!(quest(ACTIVE_QUEST)["deadline_micros"], "0");
    assert_eq!(quest(ACTIVE_QUEST)["failed"], "false");
    assert_eq!(
        shard.query_rows(&format!(
            "SELECT area_bit FROM game_character_explored WHERE character_guid = {guid}"
        ))[0]["area_bit"],
        AREA_BIT.to_string()
    );
    assert_eq!(
        shard
            .query_rows(&format!(
                "SELECT node_id FROM game_character_taxi_node WHERE character_guid = {guid}"
            ))
            .len(),
        1
    );
    assert_eq!(
        shard.query_rows("SELECT character_guid FROM game_character_migration WHERE source_key = 'vmangos-main/7'")
            [0]["character_guid"],
        *guid
    );

    // vmangos `Player::GiveLevel` restarts Level Played Time.
    let played = |shard: &Standalone| {
        let row = shard
            .query_rows(&format!(
                "SELECT level_played_start_secs FROM game_character WHERE guid = {guid}"
            ))
            .remove(0);
        row["level_played_start_secs"].clone()
    };
    assert_eq!(played(&shard), "3000", "600 s at the source level");
    shard.assert_call("debug_set_level", &[guid, "21"]);
    assert_eq!(played(&shard), "3600", "the new level has no played time");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_rewarded_repeatable_quest_in_the_log_keeps_its_reward_record() {
    let (shard, catalogue) = realm("character-migration-repeatable-retake");
    shard.assert_sql(&format!(
        "UPDATE game_quest_template SET repeatable = true WHERE entry = {REWARDED_QUEST}"
    ));
    let output = migrate(&shard, &migration(&catalogue, 7, "Migrant"));
    shard.assert_output_success(&output, "migrate_character");
    let guid = guid_of(&shard, "Migrant");

    let quests = shard.query_rows(&format!(
        "SELECT rewarded FROM game_character_quest \
         WHERE character_guid = {guid} AND quest_entry = {REWARDED_QUEST}"
    ));
    assert_eq!(quests.len(), 1, "{quests:?}");
    assert_eq!(
        quests[0]["rewarded"], "false",
        "the quest returns to the log"
    );
    let retakes = shard.query_rows(&format!(
        "SELECT quest_entry FROM game_character_quest_retake WHERE character_guid = {guid}"
    ));
    assert_eq!(retakes.len(), 1, "{retakes:?}");
    assert_eq!(retakes[0]["quest_entry"], REWARDED_QUEST.to_string());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_migrated_character_keeps_its_combat_skills_at_first_login() {
    const SWORDS: u32 = 43;
    const DEFENSE: u32 = 95;
    const POLEARMS: u32 = 229;
    let (shard, catalogue) = realm("character-migration-skills-login");
    for (line, name) in [(SWORDS, "Swords"), (DEFENSE, "Defense")] {
        shard.insert_row("game_skill_line", &[("skill_line", &line), ("name", &name)]);
    }
    shard.insert_row(
        "game_skill_ability",
        &[
            ("id", &5_099_700),
            ("spell_id", &catalogue.spell),
            ("skill_line", &POLEARMS),
            ("acquire_method", &2),
        ],
    );
    let mut plan = migration(&catalogue, 7, "Migrant");
    plan["skills"] = json!([
        {"skill_line": SWORDS, "current": 57, "max_rank": 100},
        {"skill_line": DEFENSE, "current": 80, "max_rank": 100},
    ]);
    shard.assert_output_success(&migrate(&shard, &plan), "migrate_character");
    let guid = guid_of(&shard, "Migrant");
    let account_id =
        shard.query_rows("SELECT id FROM game_account WHERE username = 'MIGRANT'")[0]["id"].clone();

    let key = serde_json::to_string(&vec![7u8; 40]).unwrap();
    shard.assert_call(
        "establish_session",
        &[&account_id, &key, r#"{"__identity__":"0x1"}"#],
    );
    shard.assert_call("gw_player_login", &[&account_id, &actor(&guid)]);

    let skill = |line: u32| {
        shard
            .query_rows(&format!(
                "SELECT current, max_rank FROM game_player_skill WHERE character_guid = {guid} AND skill_line = {line}"
            ))
            .pop()
            .map(|row| (row["current"].clone(), row["max_rank"].clone()))
    };
    assert_eq!(skill(SWORDS), Some(("57".into(), "100".into())));
    assert_eq!(skill(DEFENSE), Some(("80".into(), "100".into())));
    assert_eq!(skill(POLEARMS), Some(("100".into(), "100".into())));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_rerun_of_the_same_source_character_changes_nothing() {
    let (shard, catalogue) = realm("character-migration-rerun");
    let plan = migration(&catalogue, 7, "Migrant");
    shard.assert_output_success(&migrate(&shard, &plan), "first migrate_character");
    let guid = guid_of(&shard, "Migrant");
    shard.assert_output_success(&migrate(&shard, &plan), "second migrate_character");

    assert_eq!(
        shard
            .query_rows("SELECT guid FROM game_character WHERE name = 'Migrant'")
            .len(),
        1
    );
    assert_eq!(
        shard
            .query_rows(&format!(
                "SELECT guid FROM game_item_instance WHERE owner_guid = {guid}"
            ))
            .len(),
        4
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_refused_migration_leaves_no_account_or_character() {
    let (shard, catalogue) = realm("character-migration-refusal");
    let mut plan = migration(&catalogue, 7, "Migrant");
    plan["items"][0]["entry"] = json!(4_000_000_000u32);

    assert!(refusal(&migrate(&shard, &plan)).contains("is not imported"));
    assert!(shard
        .query_rows("SELECT id FROM game_account WHERE username = 'MIGRANT'")
        .is_empty());
    assert!(shard
        .query_rows("SELECT guid FROM game_character WHERE name = 'Migrant'")
        .is_empty());
    assert!(shard
        .query_rows("SELECT source_key FROM game_character_migration")
        .is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_account_name_with_other_credentials_is_refused() {
    let (shard, catalogue) = realm("character-migration-account");
    shard.assert_call("migrate_account", &[&account(0x33).to_string()]);

    let text = refusal(&migrate(&shard, &migration(&catalogue, 7, "Migrant")));
    assert!(
        text.contains("already exists with other credentials"),
        "{text}"
    );
    assert!(shard
        .query_rows("SELECT guid FROM game_character WHERE name = 'Migrant'")
        .is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn characters_of_one_source_account_share_the_migrated_account() {
    let (shard, catalogue) = realm("character-migration-shared-account");
    shard.assert_output_success(
        &migrate(&shard, &migration(&catalogue, 7, "Migrant")),
        "first",
    );
    shard.assert_output_success(&migrate(&shard, &migration(&catalogue, 8, "Alt")), "second");

    let accounts = shard.query_rows("SELECT id FROM game_account WHERE username = 'MIGRANT'");
    assert_eq!(accounts.len(), 1);
    assert_eq!(
        shard
            .query_rows(&format!(
                "SELECT guid FROM game_character WHERE account_id = {}",
                accounts[0]["id"]
            ))
            .len(),
        2
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_character_saved_in_an_instance_arrives_at_its_home_bind() {
    let (shard, catalogue) = realm("character-migration-instance");
    let mut plan = migration(&catalogue, 7, "Migrant");
    plan["position"] = json!({"some": position(5099036, 10.0)});
    shard.assert_output_success(&migrate(&shard, &plan), "migrate_character");

    let character =
        &shard.query_rows("SELECT map_id, x FROM game_character WHERE name = 'Migrant'")[0];
    assert_eq!(character["map_id"], "0");
    assert_eq!(character["x"].parse::<f32>().unwrap(), 50.0);
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

fn letter(catalogue: &Catalogue, source_mail_id: u64, sender_kind: u8) -> Value {
    json!({
        "source": "vmangos-main",
        "source_mail_id": source_mail_id,
        "source_item_guid": 0,
        "recipient_source_guid": 7,
        "sender_kind": sender_kind,
        "sender_source_guid": 8,
        "sender_entry": 1234,
        "subject": "Your reward",
        "body": "Well done.",
        "attachment": {"some": {
            "entry": catalogue.stack,
            "stack_count": 3,
            "durability": 0,
            "enchant_id": 0,
            "random_property_id": 0,
            "soulbound": false,
            "text": {"some": "A copied letter"},
            "unlocked": false,
            "gift": {"none": []},
        }},
        "money": 500,
        "cod": 0,
        "checked": 0x11,
        "mail_template_id": 0,
        "expire_secs": now_secs() + 10 * 86_400,
        "deliver_secs": 1_700_000_000u64,
    })
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_migrated_letter_reaches_its_migrated_recipient_once() {
    let (shard, catalogue) = realm("character-migration-letter");
    shard.assert_output_success(
        &migrate(&shard, &migration(&catalogue, 7, "Migrant")),
        "Migrant",
    );
    shard.assert_output_success(&migrate(&shard, &migration(&catalogue, 8, "Alt")), "Alt");
    let plan = letter(&catalogue, 40, 0).to_string();
    shard.assert_call("migrate_letter", &[&plan]);
    shard.assert_call("migrate_letter", &[&plan]);

    let recipient = guid_of(&shard, "Migrant");
    let mail = shard.query_rows(&format!(
        "SELECT sender_guid, sender_kind, item_entry, item_text_id, money, was_read, check_flags FROM game_mail WHERE recipient_guid = {recipient}"
    ));
    assert_eq!(mail.len(), 1);
    assert_eq!(mail[0]["sender_guid"], guid_of(&shard, "Alt"));
    assert_eq!(mail[0]["item_entry"], catalogue.stack.to_string());
    assert_eq!(mail[0]["money"], "500");
    assert_eq!(mail[0]["was_read"], "true");
    assert_eq!(mail[0]["check_flags"], "16");
    let text = shard.query_rows(&format!(
        "SELECT text FROM game_item_text WHERE id = {}",
        mail[0]["item_text_id"]
    ));
    assert_eq!(text[0]["text"], "A copied letter");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_letter_for_a_character_that_was_not_migrated_is_refused() {
    let (shard, catalogue) = realm("character-migration-letter-recipient");
    let text = refusal(&shard.call("migrate_letter", &[&letter(&catalogue, 40, 3).to_string()]));
    assert!(text.contains("is not a migrated Character"), "{text}");
    assert!(shard.query_rows("SELECT id FROM game_mail").is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_letter_copy_in_the_inventory_keeps_its_text() {
    let (shard, catalogue) = realm("character-migration-letter-copy");
    let mut plan = migration(&catalogue, 7, "Migrant");
    plan["items"][1]["text"] = json!({"some": "Dear Migrant"});
    shard.assert_output_success(&migrate(&shard, &plan), "migrate_character");

    let guid = guid_of(&shard, "Migrant");
    let item = &shard.query_rows(&format!(
        "SELECT item_text_id FROM game_item_instance WHERE owner_guid = {guid} AND slot = 123"
    ))[0];
    let text = shard.query_rows(&format!(
        "SELECT text, letters FROM game_item_text WHERE id = {}",
        item["item_text_id"]
    ));
    assert_eq!(text[0]["text"], "Dear Migrant");
    assert_eq!(text[0]["letters"], "1");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_migrated_gift_stays_wrapped_and_a_picked_lockbox_stays_open() {
    let (shard, catalogue) = realm("character-migration-gift");
    shard.assert_output_success(&migrate(&shard, &migration(&catalogue, 8, "Alt")), "Alt");
    let gift =
        json!({"some": {"entry": catalogue.bag, "unlocked": true, "creator_source_guid": 8}});
    let mut plan = migration(&catalogue, 7, "Migrant");
    plan["items"][0]["unlocked"] = json!(true);
    plan["items"][2]["gift"] = gift.clone();
    plan["items"][1]["gift"] =
        json!({"some": {"entry": catalogue.bag, "unlocked": false, "creator_source_guid": 99}});
    shard.assert_output_success(&migrate(&shard, &plan), "migrate_character");
    let mut parcel = letter(&catalogue, 40, 0);
    parcel["attachment"]["some"]["gift"] = gift;
    shard.assert_call("migrate_letter", &[&parcel.to_string()]);

    let (guid, wrapper) = (guid_of(&shard, "Migrant"), guid_of(&shard, "Alt"));
    let item_at = |slot: u8| {
        shard.query_rows(&format!(
            "SELECT guid FROM game_item_instance WHERE owner_guid = {guid} AND slot = {slot} AND bank_position = 0"
        ))[0]["guid"]
            .clone()
    };
    let flags_of = |item: String| {
        shard.query_rows(&format!(
            "SELECT unlocked, wrapped_entry, wrapped_unlocked, gift_creator_guid FROM game_item_dynflags WHERE item_guid = {item}"
        ))[0]
            .clone()
    };
    let lockbox = flags_of(item_at(19));
    assert_eq!(
        (
            lockbox["unlocked"].as_str(),
            lockbox["wrapped_entry"].as_str()
        ),
        ("true", "0")
    );
    let wrapped = flags_of(item_at(63));
    assert_eq!(wrapped["wrapped_entry"], catalogue.bag.to_string());
    assert_eq!(wrapped["wrapped_unlocked"], "true");
    assert_eq!(wrapped["gift_creator_guid"], wrapper);
    let early = flags_of(item_at(123));
    assert_eq!(early["wrapped_entry"], catalogue.bag.to_string());
    assert_ne!(early["gift_creator_guid"], "0");
    assert_ne!(early["gift_creator_guid"], wrapper);
    shard.assert_output_success(
        &migrate(&shard, &migration(&catalogue, 99, "Giver")),
        "Giver",
    );
    assert_eq!(early["gift_creator_guid"], guid_of(&shard, "Giver"));
    assert_eq!(flags_of(item_at(123)), early);

    let mailed = shard.query_rows("SELECT dynflags FROM game_mail_dynflags");
    assert_eq!(mailed.len(), 1, "{mailed:?}");
    assert!(mailed[0]["dynflags"].contains(&wrapper), "{mailed:?}");
}

// An empty game_char_base_info admits every race and class pair, Dwarf Hunter included.
fn hunter(catalogue: &Catalogue) -> Value {
    let mut plan = migration(catalogue, 7, "Migrant");
    plan["race"] = json!(3);
    plan["class"] = json!(3);
    plan["hunter_pet"] = json!({"some": {
        "creature_entry": TEST_WOLF_ENTRY,
        "name": "Wolfie",
        "rename_allowed": false,
        "level": 18,
        "xp": 250,
        "loyalty_level": 4,
        "loyalty_progress": 300,
        "training_points": 12,
        "happiness": 2_000_000,
        "spells": [],
        "buttons": [],
        "react_state": 1,
        "untrain_cost": 0,
        "untrained_at_secs": 0,
        "saved_at_secs": 0,
        "cooldowns": [],
        "auras": [],
    }});
    plan
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_hunter_arrives_with_its_pet() {
    let (shard, catalogue) = realm("character-migration-hunter-pet");
    let plan = hunter(&catalogue);
    shard.assert_output_success(&migrate(&shard, &plan), "migrate_character");

    let guid = guid_of(&shard, "Migrant");
    let pet = &shard.query_rows(&format!(
        "SELECT pet_id, creature_entry, creature_family, name, rename_allowed, level, loyalty_level, happiness FROM game_hunter_pet WHERE owner_guid = {guid}"
    ))[0];
    assert_eq!(pet["pet_id"], guid);
    assert_eq!(pet["creature_family"], "1");
    assert_eq!(pet["name"], "Wolfie");
    assert_eq!(pet["rename_allowed"], "false");
    assert_eq!(pet["level"], "18");
    assert_eq!(pet["loyalty_level"], "4");
    assert_eq!(
        pet["happiness"],
        lyracore_shared::constants::MAX_HUNTER_PET_HAPPINESS.to_string()
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_migrated_pet_keeps_its_react_state_its_last_untraining_and_the_spells_and_bar_that_exist_here()
{
    const ACT_DISABLED: u32 = 0x81;
    const ACT_ENABLED: u32 = 0xC1;
    const MISSING_SPELL: u32 = 9_999_999;
    let button = |action: u32, state: u32| action | (state << 24);
    let (shard, catalogue) = realm("character-migration-pet-bar");
    let mut plan = hunter(&catalogue);
    let spell = catalogue.spell;
    // MaNGOS `CharmInfo::InitPetActionBar` with the known spell and a missing one on the bar.
    let mut buttons = vec![2 | (7 << 24), 1 | (7 << 24), 7 << 24];
    buttons.extend([
        button(spell, ACT_DISABLED),
        button(MISSING_SPELL, ACT_DISABLED),
        button(0, ACT_DISABLED),
        button(0, ACT_DISABLED),
    ]);
    buttons.extend([2 | (6 << 24), 1 | (6 << 24), 6 << 24]);
    plan["hunter_pet"]["some"]["spells"] = json!([
        button(spell, ACT_ENABLED),
        button(MISSING_SPELL, ACT_DISABLED)
    ]);
    plan["hunter_pet"]["some"]["buttons"] = json!(buttons);
    plan["hunter_pet"]["some"]["react_state"] = json!(0);
    plan["hunter_pet"]["some"]["untrain_cost"] = json!(5_000);
    plan["hunter_pet"]["some"]["untrained_at_secs"] = json!(1_700_000_000u64);
    shard.assert_output_success(&migrate(&shard, &plan), "migrate_character");

    let guid = guid_of(&shard, "Migrant");
    let bar = &shard.query_rows(&format!(
        "SELECT hunter_pet_id, buttons, spells FROM game_pet_bar WHERE owner_guid = {guid}"
    ))[0];
    let column = |values: &[u32]| -> String { values.iter().map(u32::to_string).collect() };
    assert_eq!(bar["hunter_pet_id"], guid);
    assert_eq!(bar["spells"], column(&[button(spell, ACT_ENABLED)]));
    buttons[3] = button(spell, ACT_ENABLED);
    buttons[4] = button(0, ACT_DISABLED);
    assert_eq!(bar["buttons"], column(&buttons));
    let state = &shard.query_rows(&format!(
        "SELECT react, untrain_cost, training_points FROM game_pet_state WHERE owner_guid = {guid}"
    ))[0];
    assert_eq!(
        state["training_points"].trim_matches(|c: char| !c.is_ascii_digit() && c != '-'),
        "12"
    );
    assert_eq!(
        [state["react"].as_str(), state["untrain_cost"].as_str()],
        ["0", "5000"],
        "the pet keeps its Passive react state and the cost of its last untraining"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_pet_for_a_character_that_is_not_a_hunter_is_refused() {
    let (shard, catalogue) = realm("character-migration-warrior-pet");
    let mut plan = hunter(&catalogue);
    plan["race"] = json!(1);
    plan["class"] = json!(1);

    let text = refusal(&migrate(&shard, &plan));
    assert!(text.contains("only a Hunter"), "{text}");
    assert!(shard
        .query_rows("SELECT pet_id FROM game_hunter_pet")
        .is_empty());
}

fn migrate_contacts(shard: &Standalone, owner: u64, list: Value) -> std::process::Output {
    let owner = owner.to_string();
    let list = list.to_string();
    shard.call("migrate_contacts", &["\"vmangos-main\"", &owner, &list])
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn friends_and_ignores_arrive_once_between_migrated_characters() {
    let (shard, catalogue) = realm("character-migration-contacts");
    shard.assert_output_success(
        &migrate(&shard, &migration(&catalogue, 7, "Migrant")),
        "Migrant",
    );
    shard.assert_output_success(&migrate(&shard, &migration(&catalogue, 8, "Alt")), "Alt");
    let list = json!([
        {"target_source_guid": 8, "ignore": false},
        {"target_source_guid": 8, "ignore": true},
    ]);
    shard.assert_output_success(&migrate_contacts(&shard, 7, list.clone()), "contacts");

    let owner = guid_of(&shard, "Migrant");
    let rows = format!(
        "SELECT target_guid, is_ignore FROM game_character_contact WHERE owner_guid = {owner}"
    );
    let contacts = shard.query_rows(&rows);
    assert_eq!(contacts.len(), 2);
    assert!(contacts
        .iter()
        .all(|row| row["target_guid"] == guid_of(&shard, "Alt")));

    shard.assert_sql(&format!(
        "DELETE FROM game_character_contact WHERE owner_guid = {owner}"
    ));
    shard.assert_output_success(&migrate_contacts(&shard, 7, list), "contacts rerun");
    assert!(shard.query_rows(&rows).is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_contact_with_a_character_that_was_not_migrated_is_skipped() {
    let (shard, catalogue) = realm("character-migration-contact-target");
    shard.assert_output_success(
        &migrate(&shard, &migration(&catalogue, 7, "Migrant")),
        "Migrant",
    );
    shard.assert_output_success(&migrate(&shard, &migration(&catalogue, 8, "Alt")), "Alt");

    let list = json!([
        {"target_source_guid": 99, "ignore": false},
        {"target_source_guid": 8, "ignore": false},
    ]);
    shard.assert_output_success(&migrate_contacts(&shard, 7, list), "contacts");
    let contacts = shard.query_rows("SELECT target_guid FROM game_character_contact");
    assert_eq!(contacts.len(), 1);
    assert_eq!(contacts[0]["target_guid"], guid_of(&shard, "Alt"));
}

fn guild(members: Value) -> String {
    let ranks: Vec<Value> = ["Leader", "Officer", "Veteran", "Member", "Initiate"]
        .iter()
        .enumerate()
        .map(|(rank_id, name)| json!({"rank_id": rank_id, "name": name, "rights": 0x41}))
        .collect();
    json!({
        "source": "vmangos-main",
        "source_guild_id": 3,
        "name": "Old Friends",
        "leader_source_guid": 7,
        "motd": "Welcome home",
        "info": "From the old realm",
        "emblem_style": 1,
        "emblem_color": 2,
        "border_style": 3,
        "border_color": 4,
        "background_color": 5,
        "ranks": ranks,
        "members": members,
    })
    .to_string()
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_guild_of_migrated_characters_keeps_its_ranks_members_and_notes() {
    let (shard, catalogue) = realm("character-migration-guild");
    shard.assert_output_success(
        &migrate(&shard, &migration(&catalogue, 7, "Migrant")),
        "Migrant",
    );
    shard.assert_output_success(&migrate(&shard, &migration(&catalogue, 8, "Alt")), "Alt");
    let plan = guild(json!([
        {"source_guid": 7, "rank_id": 0, "public_note": "Founder", "officer_note": ""},
        {"source_guid": 8, "rank_id": 3, "public_note": "Alt", "officer_note": "Trusted"},
    ]));
    shard.assert_call("migrate_guild", &[&plan]);
    shard.assert_call("migrate_guild", &[&plan]);

    let guilds = shard.query_rows("SELECT guild_id, leader_guid, motd, emblem_style FROM game_guild WHERE name = 'Old Friends'");
    assert_eq!(guilds.len(), 1);
    assert_eq!(guilds[0]["leader_guid"], guid_of(&shard, "Migrant"));
    assert_eq!(guilds[0]["motd"], "Welcome home");
    let id = &guilds[0]["guild_id"];
    let ranks = shard.query_rows(&format!(
        "SELECT rank_id, name FROM game_guild_rank WHERE guild_id = {id}"
    ));
    assert_eq!(ranks.len(), 5);
    assert!(ranks
        .iter()
        .any(|rank| rank["rank_id"] == "1" && rank["name"] == "Officer"));
    let alt = &shard.query_rows(&format!(
        "SELECT rank_id, officer_note FROM game_guild_member WHERE character_guid = {}",
        guid_of(&shard, "Alt")
    ))[0];
    assert_eq!(alt["rank_id"], "3");
    assert_eq!(alt["officer_note"], "Trusted");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_guild_member_that_was_not_migrated_is_skipped() {
    let (shard, catalogue) = realm("character-migration-guild-member");
    shard.assert_output_success(
        &migrate(&shard, &migration(&catalogue, 7, "Migrant")),
        "Migrant",
    );
    let plan = guild(json!([
        {"source_guid": 7, "rank_id": 0, "public_note": "", "officer_note": ""},
        {"source_guid": 99, "rank_id": 4, "public_note": "", "officer_note": ""},
    ]));
    shard.assert_call("migrate_guild", &[&plan]);

    let guilds = shard.query_rows("SELECT guild_id FROM game_guild WHERE name = 'Old Friends'");
    assert_eq!(guilds.len(), 1);
    let members = shard.query_rows(&format!(
        "SELECT character_guid FROM game_guild_member WHERE guild_id = {}",
        guilds[0]["guild_id"]
    ));
    assert_eq!(members.len(), 1);
}
