mod support;

use lyracore_package_delta::fixture_ids::TEST_WOLF_ENTRY;
use support::{actor, number, Row, Standalone};

const CHARACTER: &str = "1";
const TRANSFER: &str = "509647";
const FIRST_QUEST: u32 = 5_096_470;
const DEADLINE_MICROS: i64 = 9_999_999_999_999_999;

fn shard(name: &str, guid_base: &str) -> Standalone {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &[guid_base]);
    shard
}

fn quests(shard: &Standalone) -> Vec<Row> {
    let mut rows = shard.query_rows(&format!(
        "SELECT character_guid, quest_entry, counts, rewarded, deadline_micros, failed \
         FROM game_character_quest WHERE character_guid = {CHARACTER}"
    ));
    rows.sort_by_key(|row| number::<u32>(row, "quest_entry"));
    rows
}

fn retakes(shard: &Standalone) -> Vec<Row> {
    shard.query_rows(&format!(
        "SELECT quest_entry FROM game_character_quest_retake WHERE character_guid = {CHARACTER}"
    ))
}

fn seed_quests(shard: &Standalone) {
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    shard.assert_call("debug_spawn_player_entity", &[CHARACTER]);
    shard.assert_sql(&format!(
        "DELETE FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_creature_template SET faction_template = 35 WHERE entry = {TEST_WOLF_ENTRY}"
    ));

    for offset in 0..4 {
        let entry = FIRST_QUEST + offset;
        shard.insert_row(
            "game_quest_template",
            &[
                ("entry", &entry),
                ("quest_level", &2),
                ("title", &"Transfer quest"),
                ("zone_or_sort", &12),
            ],
        );
        for objective in 0..4 {
            let id = u64::from(entry) * 4 + objective;
            let required_count = 4 - objective;
            shard.insert_row(
                "game_quest_objective",
                &[
                    ("id", &id),
                    ("quest_entry", &entry),
                    ("obj_index", &objective),
                    ("target_entry", &TEST_WOLF_ENTRY),
                    ("required_count", &required_count),
                ],
            );
        }
        let objectives = shard.query_rows(&format!(
            "SELECT * FROM game_quest_objective WHERE quest_entry = {entry}"
        ));
        assert_eq!(objectives.len(), 4, "{objectives:?}");
        shard.assert_call("debug_grant_quest", &[CHARACTER, &entry.to_string()]);
        shard.assert_call(
            "debug_spawn_at_feet",
            &[CHARACTER, &TEST_WOLF_ENTRY.to_string(), "5"],
        );
        let wolf = shard.query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY} AND dead = false"
        ));
        shard.assert_call("debug_apply_damage", &[&wolf[0]["guid"], "1", CHARACTER]);
        shard.assert_call(
            "debug_kill_nearest",
            &[CHARACTER, &TEST_WOLF_ENTRY.to_string()],
        );
    }

    shard.assert_sql(&format!(
        "UPDATE game_character_quest SET rewarded = true WHERE quest_entry = {FIRST_QUEST}"
    ));
    shard.assert_call(
        "debug_expire_quest",
        &[CHARACTER, &(FIRST_QUEST + 1).to_string()],
    );
    shard.assert_sql(&format!(
        "UPDATE game_character_quest SET deadline_micros = {DEADLINE_MICROS} \
         WHERE quest_entry = {}",
        FIRST_QUEST + 2
    ));
    shard.insert_row(
        "game_character_quest_retake",
        &[
            ("id", &1u64),
            ("character_guid", &CHARACTER.parse::<u64>().unwrap()),
            ("quest_entry", &(FIRST_QUEST + 3)),
        ],
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn quest_progress_survives_cross_shard_transfer_and_world_port() {
    let source = shard("quest-transfer-source", "0");
    let destination = shard("quest-transfer-destination", "1000000000");
    seed_quests(&source);
    // Character 1 holds a prompt and has also offered one to a member staying behind.
    for (receiver, starter) in [(1u64, 2u64), (3, 1)] {
        source.insert_row(
            "game_quest_share",
            &[
                ("receiver_guid", &receiver),
                ("sharer_guid", &starter),
                ("quest_entry", &FIRST_QUEST),
                ("connection", &42u128),
                ("offered", &17u64),
            ],
        );
    }
    let held = "SELECT * FROM game_quest_share WHERE receiver_guid = 1";
    let given = "SELECT * FROM game_quest_share WHERE receiver_guid = 3";
    let prompt = source.query_rows(held);
    let other = source.query_rows(given);
    assert_eq!((prompt.len(), other.len()), (1, 1));
    let before = quests(&source);
    let log_query =
        format!("SELECT entries FROM game_character_quest_log WHERE character_guid = {CHARACTER}");
    let before_log = source.query_rows(&log_query);
    assert_eq!(before_log.len(), 1);
    assert_eq!(before.len(), 4);
    for (row, expected_counts) in before.iter().zip(["4321", "3321", "2221", "1111"]) {
        assert_eq!(row["counts"], expected_counts, "{before:?}");
    }
    for (row, (rewarded, failed, deadline)) in before.iter().zip([
        (true, false, 0),
        (false, true, 0),
        (false, false, DEADLINE_MICROS),
        (false, false, 0),
    ]) {
        assert_eq!(row["rewarded"], rewarded.to_string());
        assert_eq!(row["failed"], failed.to_string());
        assert_eq!(number::<i64>(row, "deadline_micros"), deadline);
    }

    source.assert_call(
        "begin_transfer",
        &[
            TRANSFER,
            &actor(CHARACTER),
            "0",
            "0",
            "1200",
            "1200",
            "50",
            "0",
            "true",
        ],
    );
    assert_eq!(
        quests(&source),
        before,
        "Escrow preserves the source quests"
    );
    let out = source.query_rows(&format!(
        "SELECT blob FROM game_transfer_out WHERE transfer_id = {TRANSFER}"
    ));
    let blob = serde_json::to_string(out[0]["blob"].strip_prefix("0x").unwrap()).unwrap();
    let system = actor("0");
    destination.assert_call("import_character_blob", &[TRANSFER, &blob, &system]);
    assert_eq!(quests(&destination), before, "import preserves every quest");
    assert_eq!(destination.query_rows(&log_query), before_log);
    let retake = retakes(&destination);
    assert_eq!(
        retake.len(),
        1,
        "the reward record of a retaken quest moves"
    );
    assert_eq!(number::<u32>(&retake[0], "quest_entry"), FIRST_QUEST + 3);
    source.assert_call("confirm_import", &[TRANSFER, &system]);
    source.assert_call("finish_transfer", &[TRANSFER, &system]);
    assert!(quests(&source).is_empty(), "the source quests left once");
    assert!(source.query_rows(&log_query).is_empty());
    assert!(retakes(&source).is_empty());
    assert_eq!(destination.query_rows(held), prompt);
    assert!(source.query_rows(held).is_empty());
    assert_eq!(source.query_rows(given), other);
    assert!(destination.query_rows(given).is_empty());
    destination.assert_call("release_transfer", &[TRANSFER, &system]);
    assert_eq!(
        quests(&destination),
        before,
        "release preserves every quest"
    );

    let key = serde_json::to_string(&vec![7u8; 40]).unwrap();
    destination.assert_call(
        "establish_session",
        &["1", &key, r#"{"__identity__":"0x1"}"#],
    );
    destination.assert_call("gw_player_world_port", &["1", &actor(CHARACTER)]);
    assert_eq!(
        quests(&destination),
        before,
        "world-port entry preserves every quest"
    );
    assert_eq!(
        destination
            .query_rows("SELECT guid FROM game_world_entity WHERE guid = 1")
            .len(),
        1,
        "the transferred Character entered the world"
    );
}
