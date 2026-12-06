// vmangos d9173eca Player::AddQuest, RewardQuest, OnGossipSelect and GetGossipTextId start these.
mod support;

use lyracore_package_delta::fixture_ids::SCENARIO_QUESTGIVER_ENTRY;
use lyracore_shared::constants::{gossip_option, npc_flags};
use lyracore_shared::eventai::{gossip_script_scope, ScriptTable};
use serde_json::json;
use support::{poll_until, Standalone, POLL_TIMEOUT};

const CHARACTER: &str = "1";
const QUEST: u32 = 5_117_000;
const ACCEPT_SCRIPT: u32 = 5_117_001;
const REWARD_SCRIPT: u32 = 5_117_002;
const OPTION_SCRIPT: u32 = 5_117_003;
const GREETING_SCRIPT: u32 = 5_117_004;
const REFUSED_SCRIPT: u32 = 5_117_005;
const OPTION: u32 = 5_117_100;
const GREETING_TEXT: u32 = 5_117_200;
const DELAY_MS: u32 = 8000;
const GOSSIP_HELLO: u32 = 0x17b;
const GOSSIP_MESSAGE: u16 = 0x17d;
const NEW_TAXI_PATH: u16 = 0x1af;

fn stage(name: &str) -> (Standalone, u64) {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    shard.assert_call("debug_spawn_player_entity", &[CHARACTER]);
    shard.assert_call(
        "debug_spawn_at_feet",
        &[CHARACTER, &SCENARIO_QUESTGIVER_ENTRY.to_string(), "2.0"],
    );
    let npc: u64 = shard
        .query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE entry = {SCENARIO_QUESTGIVER_ENTRY}"
        ))
        .iter()
        .map(|row| row["guid"].parse().unwrap())
        .max()
        .unwrap();
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET npc_flags = {}, faction_template = 35 WHERE guid = {npc}",
        npc_flags::GOSSIP | npc_flags::QUESTGIVER
    ));
    shard.assert_sql(&format!(
        "DELETE FROM game_creature_quest WHERE creature_entry = {SCENARIO_QUESTGIVER_ENTRY}"
    ));
    shard.insert_row(
        "game_quest_template",
        &[
            ("entry", &QUEST),
            ("min_level", &1),
            ("quest_level", &1),
            ("title", &"Scripted quest"),
            ("zone_or_sort", &12),
        ],
    );
    for role in [0u8, 1] {
        shard.insert_row(
            "game_creature_quest",
            &[
                ("id", &(u64::from(QUEST) + u64::from(role))),
                ("creature_entry", &SCENARIO_QUESTGIVER_ENTRY),
                ("quest_entry", &QUEST),
                ("role", &role),
            ],
        );
    }
    (shard, npc)
}

fn stand(stand_state: u8) -> String {
    format!(
        "0,0,0,source>source,failure-policy:continue\
         ~0,0,1,source>optional-selected,set-stand-state:{stand_state}"
    )
}

fn load_scripts(shard: &Standalone, scripts: &[(ScriptTable, u32, String)]) {
    let packed = scripts
        .iter()
        .map(|(table, id, steps)| format!("{},{id};{steps}", *table as u8))
        .collect::<Vec<_>>()
        .join("\n");
    shard.assert_call("debug_load_scripts", &[&format!("{packed:?}")]);
}

fn quest_scripts(shard: &Standalone, start_script: u32, complete_script: u32) {
    shard.insert_row(
        "game_quest_script",
        &[
            ("quest_entry", &QUEST),
            ("start_script", &start_script),
            ("complete_script", &complete_script),
        ],
    );
}

fn stand_state(shard: &Standalone, npc: u64) -> u64 {
    shard.query_rows(&format!(
        "SELECT unit_bytes_1 FROM game_world_entity WHERE guid = {npc}"
    ))[0]["unit_bytes_1"]
        .parse::<u64>()
        .unwrap()
        & 0xff
}

#[track_caller]
fn assert_stands(shard: &Standalone, npc: u64, expected: u64, why: &str) {
    assert!(
        poll_until(POLL_TIMEOUT, || stand_state(shard, npc) == expected),
        "{why}"
    );
}

fn runs_of(shard: &Standalone, table: ScriptTable, script: u32) -> usize {
    shard
        .query_rows(&format!(
            "SELECT id FROM game_creature_ai_relay_run WHERE relay_id = {}",
            table.relay_id(script).unwrap()
        ))
        .len()
}

fn accept(shard: &Standalone, npc: u64) {
    shard.assert_call(
        "debug_accept_quest",
        &[CHARACTER, &npc.to_string(), &QUEST.to_string()],
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_quest_accept_script_runs_its_commands_in_order_with_their_delays() {
    let (shard, npc) = stage("quest-script-accept");
    quest_scripts(&shard, ACCEPT_SCRIPT, REWARD_SCRIPT);
    load_scripts(
        &shard,
        &[
            (
                ScriptTable::QuestStart,
                ACCEPT_SCRIPT,
                format!(
                    "0,0,0,source>source,failure-policy:continue\
                     ~0,0,1,source>optional-selected,set-stand-state:1\
                     ~0,1,3,source>optional-selected,set-stand-state:3\
                     ~{DELAY_MS},0,5,source>optional-selected,\
                     creature-control:script-quest-event:{QUEST}:0:0\
                     ~{DELAY_MS},1,7,source>optional-selected,set-stand-state:8"
                ),
            ),
            (ScriptTable::QuestEnd, REWARD_SCRIPT, stand(7)),
        ],
    );

    accept(&shard, npc);

    let credits = || {
        shard.query_rows(&format!(
            "SELECT quest_entry FROM game_character_quest_event_credit \
             WHERE character_guid = {CHARACTER}"
        ))
    };
    assert_stands(
        &shard,
        npc,
        3,
        "the commands due at once run in priority order",
    );
    assert!(credits().is_empty(), "a delayed command ran at once");
    assert_eq!(runs_of(&shard, ScriptTable::QuestStart, ACCEPT_SCRIPT), 1);
    assert!(
        poll_until(POLL_TIMEOUT, || credits().len() == 1),
        "the delayed credit never reached the Character, the script's target"
    );
    assert_eq!(credits()[0]["quest_entry"], QUEST.to_string());
    assert_stands(&shard, npc, 8, "the last delayed command never ran");
    assert!(poll_until(POLL_TIMEOUT, || runs_of(
        &shard,
        ScriptTable::QuestStart,
        ACCEPT_SCRIPT
    ) == 0));
    assert_eq!(runs_of(&shard, ScriptTable::QuestEnd, REWARD_SCRIPT), 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_quest_completion_script_runs_when_the_quest_is_rewarded() {
    let (shard, npc) = stage("quest-script-reward");
    quest_scripts(&shard, ACCEPT_SCRIPT, REWARD_SCRIPT);
    load_scripts(
        &shard,
        &[
            (ScriptTable::QuestStart, ACCEPT_SCRIPT, stand(3)),
            (ScriptTable::QuestEnd, REWARD_SCRIPT, stand(7)),
        ],
    );
    // A quest granted without a giver starts no script, as vmangos starts none without one.
    shard.assert_call("debug_grant_quest", &[CHARACTER, &QUEST.to_string()]);
    assert_eq!(runs_of(&shard, ScriptTable::QuestStart, ACCEPT_SCRIPT), 0);

    shard.assert_call(
        "debug_turn_in_quest",
        &[CHARACTER, &npc.to_string(), &QUEST.to_string(), "0"],
    );

    assert_stands(&shard, npc, 7, "the completion script never ran");
    assert_eq!(runs_of(&shard, ScriptTable::QuestStart, ACCEPT_SCRIPT), 0);
    let quest = shard.query_rows(&format!(
        "SELECT rewarded FROM game_character_quest WHERE quest_entry = {QUEST}"
    ));
    assert_eq!(quest[0]["rewarded"], "true");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_gossip_option_script_runs_when_the_option_is_chosen() {
    let (shard, npc) = stage("gossip-script-option");
    for (row_id, option_index) in [(OPTION, 0u32), (OPTION + 1, 1)] {
        shard.insert_row(
            "game_gossip_option",
            &[
                ("row_id", &row_id),
                ("entry", &SCENARIO_QUESTGIVER_ENTRY),
                ("option_index", &option_index),
                ("text", &"Tell me more"),
                ("action", &gossip_option::GOSSIP),
            ],
        );
    }
    shard.insert_row(
        "game_gossip_script",
        &[
            ("id", &1),
            ("scope", &gossip_script_scope::ENTRY_OPTION),
            ("owner", &OPTION),
            ("script_id", &OPTION_SCRIPT),
        ],
    );
    load_scripts(&shard, &[(ScriptTable::Gossip, OPTION_SCRIPT, stand(5))]);
    let select = |row_id: u32| {
        shard.assert_call(
            "debug_gossip_select",
            &[
                CHARACTER,
                &npc.to_string(),
                "0",
                &row_id.to_string(),
                "0",
                &gossip_option::GOSSIP.to_string(),
            ],
        );
    };

    select(OPTION + 1);
    assert_eq!(
        runs_of(&shard, ScriptTable::Gossip, OPTION_SCRIPT),
        0,
        "an option without a script starts none"
    );
    select(OPTION);
    assert_stands(&shard, npc, 5, "the option's script never ran");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_gossip_menu_script_runs_when_the_menu_opens_with_its_greeting() {
    let (shard, npc) = stage("gossip-script-greeting");
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET movement_flags = 0, unit_flags = 0 WHERE guid = {CHARACTER}"
    ));
    shard.assert_sql(&format!(
        "DELETE FROM game_gossip_menu WHERE entry = {SCENARIO_QUESTGIVER_ENTRY}"
    ));
    shard.insert_row(
        "game_gossip_menu",
        &[
            ("entry", &SCENARIO_QUESTGIVER_ENTRY),
            ("text_id", &GREETING_TEXT),
        ],
    );
    shard.insert_row(
        "game_gossip_script",
        &[
            ("id", &1),
            ("scope", &gossip_script_scope::ENTRY_GREETING),
            ("owner", &SCENARIO_QUESTGIVER_ENTRY),
            ("text_id", &GREETING_TEXT),
            ("script_id", &GREETING_SCRIPT),
        ],
    );
    load_scripts(&shard, &[(ScriptTable::Gossip, GREETING_SCRIPT, stand(5))]);
    let mut wire = shard.connect_reducers(&["SELECT * FROM game_native_packet"]);
    wire.call("native_world_open", json!([42])).unwrap();
    wire.call("debug_native_enter_world", json!([1])).unwrap();
    assert_eq!(runs_of(&shard, ScriptTable::Gossip, GREETING_SCRIPT), 0);

    wire.call(
        "native_world_receive",
        json!([GOSSIP_HELLO, npc.to_le_bytes().to_vec()]),
    )
    .unwrap();

    assert_stands(&shard, npc, 5, "the greeting's script never ran");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_hello_that_only_teaches_a_flight_path_starts_no_greeting_script() {
    let (shard, npc) = stage("gossip-script-taxi-hello");
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET movement_flags = 0, unit_flags = 0 WHERE guid = {CHARACTER}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET npc_flags = {} WHERE guid = {npc}",
        npc_flags::GOSSIP | npc_flags::TAXI
    ));
    // A quest would keep the menu open.
    shard.assert_sql(&format!(
        "DELETE FROM game_creature_quest WHERE creature_entry = {SCENARIO_QUESTGIVER_ENTRY}"
    ));
    shard.assert_sql(&format!(
        "DELETE FROM game_gossip_menu WHERE entry = {SCENARIO_QUESTGIVER_ENTRY}"
    ));
    shard.insert_row(
        "game_gossip_menu",
        &[
            ("entry", &SCENARIO_QUESTGIVER_ENTRY),
            ("text_id", &GREETING_TEXT),
        ],
    );
    shard.insert_row(
        "game_gossip_option",
        &[
            ("row_id", &OPTION),
            ("entry", &SCENARIO_QUESTGIVER_ENTRY),
            ("text", &"I need a ride."),
            ("action", &gossip_option::TAXI),
        ],
    );
    let at = shard
        .query_rows(&format!(
            "SELECT map_id, x, y, z FROM game_world_entity WHERE guid = {npc}"
        ))
        .remove(0);
    let coordinate = |column: &str| at[column].parse::<f32>().unwrap();
    shard.insert_row(
        "game_taxi_node",
        &[
            ("id", &5_117_300),
            ("client_node_id", &100),
            ("map_id", &at["map_id"].parse::<u32>().unwrap()),
            ("x", &coordinate("x")),
            ("y", &(coordinate("y") + 1.0)),
            ("z", &coordinate("z")),
            ("name", &"Greeting fixture"),
            ("mount_display_alliance", &1147),
        ],
    );
    shard.insert_row(
        "game_gossip_script",
        &[
            ("id", &1),
            ("scope", &gossip_script_scope::ENTRY_GREETING),
            ("owner", &SCENARIO_QUESTGIVER_ENTRY),
            ("text_id", &GREETING_TEXT),
            ("script_id", &GREETING_SCRIPT),
        ],
    );
    // The late command keeps a started run in the table.
    let steps = format!(
        "{}~60000,0,3,source>optional-selected,set-stand-state:8",
        stand(5)
    );
    load_scripts(&shard, &[(ScriptTable::Gossip, GREETING_SCRIPT, steps)]);
    let mut wire = shard.connect_reducers(&["SELECT * FROM game_native_packet"]);
    wire.call("native_world_open", json!([42])).unwrap();
    wire.call("debug_native_enter_world", json!([1])).unwrap();
    wire.drain_packets();
    let mut hello = || {
        wire.call(
            "native_world_receive",
            json!([GOSSIP_HELLO, npc.to_le_bytes().to_vec()]),
        )
        .unwrap()
        .packets()
        .iter()
        .filter_map(|packet| packet.opcode)
        .filter(|opcode| [NEW_TAXI_PATH, GOSSIP_MESSAGE].contains(opcode))
        .collect::<Vec<_>>()
    };

    assert_eq!(hello(), [NEW_TAXI_PATH], "the first hello only teaches");
    assert_eq!(runs_of(&shard, ScriptTable::Gossip, GREETING_SCRIPT), 0);

    assert_eq!(hello(), [GOSSIP_MESSAGE]);
    assert_eq!(runs_of(&shard, ScriptTable::Gossip, GREETING_SCRIPT), 1);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_script_the_import_refused_runs_nothing() {
    let (shard, npc) = stage("quest-script-refused");
    quest_scripts(&shard, REFUSED_SCRIPT, 0);
    // The catalogue holds other scripts, and none for the quest's own.
    load_scripts(&shard, &[(ScriptTable::QuestEnd, REFUSED_SCRIPT, stand(7))]);

    accept(&shard, npc);

    let quest = shard.query_rows(&format!(
        "SELECT rewarded FROM game_character_quest WHERE quest_entry = {QUEST}"
    ));
    assert_eq!(quest.len(), 1, "the accept itself still applies");
    assert_eq!(stand_state(&shard, npc), 0);
    assert!(shard
        .query_rows("SELECT id FROM game_creature_ai_relay_run")
        .is_empty());
}

// vmangos TemporarySummon::Update: TIMED_OR_DEAD waits for the corpse to go, TIMED does not.
#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_script_summon_that_dies_keeps_its_corpse_and_a_timed_one_goes_at_its_time() {
    const STAYING_MS: u32 = 300_000;
    const TIMED_MS: u32 = 2_000;
    let (shard, npc) = stage("quest-script-summons");
    let at = shard
        .query_rows(&format!(
            "SELECT x, y, z FROM game_world_entity WHERE guid = {npc}"
        ))
        .remove(0);
    let summon = |order: u32, lifetime_ms: u32, despawn: &str| {
        format!(
            "0,0,{order},source>optional-selected,summon:{SCENARIO_QUESTGIVER_ENTRY}:\
             {lifetime_ms}:0:0:{}:{}:{}:0:{despawn}:0:0:0:0:0:0",
            at["x"], at["y"], at["z"]
        )
    };
    quest_scripts(&shard, ACCEPT_SCRIPT, 0);
    load_scripts(
        &shard,
        &[(
            ScriptTable::QuestStart,
            ACCEPT_SCRIPT,
            format!(
                "0,0,0,source>source,failure-policy:continue~{}~{}",
                summon(1, STAYING_MS, "timed-or-dead"),
                summon(3, TIMED_MS, "timed")
            ),
        )],
    );

    accept(&shard, npc);

    let expiries = |lifetime_ms: u32| {
        shard.query_rows(&format!(
            "SELECT creature_guid, remaining_ms FROM game_creature_ai_summon_expiry \
             WHERE lifetime_ms = {lifetime_ms}"
        ))
    };
    assert!(
        poll_until(POLL_TIMEOUT, || expiries(STAYING_MS).len() == 1
            && expiries(TIMED_MS).len() == 1),
        "the script summoned nothing"
    );
    let staying = expiries(STAYING_MS)[0]["creature_guid"].clone();
    let timed = expiries(TIMED_MS)[0]["creature_guid"].clone();
    shard.assert_call("debug_kill_creature", &[CHARACTER, &staying]);

    let in_world = |guid: &str| {
        shard.query_rows(&format!(
            "SELECT dead FROM game_world_entity WHERE guid = {guid}"
        ))
    };
    assert!(
        poll_until(POLL_TIMEOUT, || in_world(&timed).is_empty()),
        "the timed summon outlived its time"
    );
    // A corpse counts down the 60 s corpse time, far below the summon's own five minutes.
    assert!(
        poll_until(POLL_TIMEOUT, || expiries(STAYING_MS).iter().any(|row| {
            row["remaining_ms"].parse::<u32>().unwrap() <= 59_000
        })),
        "the dead summon never took the corpse time"
    );
    assert_eq!(
        in_world(&staying)[0]["dead"],
        "true",
        "the dead summon lost its corpse"
    );
}
