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
const SUMMON_SCRIPT: u32 = 5_117_006;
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

struct Summon {
    lifetime_ms: u32,
    despawn: &'static str,
    // The generic script the summon starts with; 0 starts none.
    script: u32,
}

impl Summon {
    fn new(lifetime_ms: u32, despawn: &'static str) -> Self {
        Self {
            lifetime_ms,
            despawn,
            script: 0,
        }
    }
}

/// Accepts a quest whose script summons each creature beside `npc`; returns their guids in order.
/// Each lifetime must differ: it is what tells the summons apart.
fn script_summons<const N: usize>(
    shard: &Standalone,
    npc: u64,
    summons: [Summon; N],
    child_scripts: &[(ScriptTable, u32, String)],
) -> [String; N] {
    let at = shard
        .query_rows(&format!(
            "SELECT x, y, z FROM game_world_entity WHERE guid = {npc}"
        ))
        .remove(0);
    let steps = summons
        .iter()
        .enumerate()
        .map(|(order, summon)| {
            format!(
                "~0,0,{},source>optional-selected,summon:{SCENARIO_QUESTGIVER_ENTRY}:\
                 {}:0:0:{}:{}:{}:0:{}:0:0:0:0:{}:0",
                order + 1,
                summon.lifetime_ms,
                at["x"],
                at["y"],
                at["z"],
                summon.despawn,
                summon.script
            )
        })
        .collect::<String>();
    let mut scripts = vec![(
        ScriptTable::QuestStart,
        ACCEPT_SCRIPT,
        format!("0,0,0,source>source,failure-policy:continue{steps}"),
    )];
    scripts.extend_from_slice(child_scripts);
    quest_scripts(shard, ACCEPT_SCRIPT, 0);
    load_scripts(shard, &scripts);

    accept(shard, npc);

    assert!(
        poll_until(POLL_TIMEOUT, || summons.iter().all(|summon| expiries(
            shard,
            summon.lifetime_ms
        )
        .len()
            == 1)),
        "the script summoned nothing"
    );
    summons.map(|summon| expiries(shard, summon.lifetime_ms)[0]["creature_guid"].clone())
}

fn expiries(shard: &Standalone, lifetime_ms: u32) -> Vec<support::Row> {
    shard.query_rows(&format!(
        "SELECT creature_guid, remaining_ms FROM game_creature_ai_summon_expiry \
         WHERE lifetime_ms = {lifetime_ms}"
    ))
}

/// Whether the creature is dead, or `None` once it has left the world.
fn dead(shard: &Standalone, guid: &str) -> Option<bool> {
    shard
        .query_rows(&format!(
            "SELECT dead FROM game_world_entity WHERE guid = {guid}"
        ))
        .first()
        .map(|row| row["dead"] == "true")
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn create_item_uses_either_player_and_continues_after_a_refused_grant() {
    let (shard, npc) = stage("quest-script-item");
    let entry = 5_117_300u32;
    shard.insert_row(
        "game_item_template",
        &[
            ("entry", &entry),
            ("name", &"Scripted item"),
            ("max_stack", &10u32),
            ("max_count", &3u32),
        ],
    );
    quest_scripts(&shard, ACCEPT_SCRIPT, 0);
    load_scripts(
        &shard,
        &[(
            ScriptTable::QuestStart,
            ACCEPT_SCRIPT,
            format!(
                "0,0,0,source>source,failure-policy:abort\
                 ~0,0,1,source>optional-selected,create-item:{entry}:2\
                 ~0,0,3,source>optional-selected,create-item:{entry}:4\
                 ~0,0,5,selected>source,create-item:{entry}:1"
            ),
        )],
    );

    accept(&shard, npc);

    assert!(poll_until(POLL_TIMEOUT, || runs_of(
        &shard,
        ScriptTable::QuestStart,
        ACCEPT_SCRIPT
    ) == 0));
    let stacks = shard.query_rows(&format!(
        "SELECT stack_count FROM game_item_instance WHERE owner_guid = {CHARACTER} AND entry = {entry}"
    ));
    assert_eq!(stacks.len(), 1);
    assert_eq!(stacks[0]["stack_count"], "3");
}

fn require_two_kills(shard: &Standalone) {
    shard.insert_row(
        "game_quest_objective",
        &[
            ("id", &u64::from(QUEST)),
            ("quest_entry", &QUEST),
            ("obj_index", &0),
            (
                "kind",
                &lyracore_shared::quest::objective_kind::KILL_CREATURE,
            ),
            ("target_entry", &SCENARIO_QUESTGIVER_ENTRY),
            ("required_count", &2),
        ],
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_delayed_remove_aura_uses_the_player_after_the_initial_swap() {
    // d9173eca ScriptCommand_RemoveAura, as in Tamed Kodo gossip 3650.
    let (shard, npc) = stage("script-player-remove-aura");
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    support::honorless_target_spell(&shard, shard.shard_name());
    let spell = support::HONORLESS_TARGET;
    quest_scripts(&shard, ACCEPT_SCRIPT, 0);
    load_scripts(
        &shard,
        &[(
            ScriptTable::QuestStart,
            ACCEPT_SCRIPT,
            format!(
                "0,0,0,source>source,failure-policy:abort\
                 ~0,0,1,selected>source,add-aura:{spell}:1\
                 ~1000,0,3,selected>source,creature-control:remove-aura:{spell}"
            ),
        )],
    );
    accept(&shard, npc);
    let count = || {
        shard.query_rows(&format!("SELECT target_guid FROM game_aura WHERE target_guid = {CHARACTER} AND spell_id = {spell}")).len()
    };
    shard.assert_call("debug_advance_roll_batch", &["1"]);
    assert_eq!(count(), 1);
    shard.assert_call("debug_advance_roll_batch", &["40"]);
    assert_eq!(count(), 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_player_source_can_receive_talk_credit_and_fail_the_unfinished_quest() {
    let (shard, npc) = stage("quest-script-failure");
    require_two_kills(&shard);
    quest_scripts(&shard, ACCEPT_SCRIPT, 0);
    load_scripts(
        &shard,
        &[(
            ScriptTable::QuestStart,
            ACCEPT_SCRIPT,
            format!(
                "0,0,0,source>source,failure-policy:abort\
                 ~0,0,1,selected>source,creature-control:talk-credit\
                 ~0,0,3,selected>source,creature-control:fail-quest:{QUEST}"
            ),
        )],
    );

    accept(&shard, npc);

    let query=format!("SELECT counts, failed FROM game_character_quest WHERE character_guid = {CHARACTER} AND quest_entry = {QUEST}");
    assert!(poll_until(POLL_TIMEOUT, || shard
        .query_rows(&query)
        .first()
        .is_some_and(|row| row["failed"] == "true")));
    let attempts = shard.query_rows(&query);
    assert_eq!(attempts[0]["counts"], "1");
    assert_eq!(attempts[0]["failed"], "true");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn conditional_termination_fails_the_quest_and_removes_later_steps() {
    let (shard, npc) = stage("quest-script-termination");
    require_two_kills(&shard);
    shard.insert_row(
        "game_gossip_condition",
        &[("condition_id", &3982), ("kind", &36), ("value_1", &3982)],
    );
    quest_scripts(&shard, ACCEPT_SCRIPT, 0);
    let steps = format!(
        "0,0,0,source>source,failure-policy:continue\
                 ~0,0,1,source>optional-selected,terminate-condition:3982:0:0\
                 ~0,0,2,source>source,set-stand-state:5\
                 ~0,0,3,source>optional-selected,terminate-condition:3982:{QUEST}:1\
                 ~0,0,4,source>source,set-stand-state:0\
                 ~8000,0,5,source>source,set-stand-state:0"
    );
    load_scripts(&shard, &[(ScriptTable::QuestStart, ACCEPT_SCRIPT, steps)]);
    accept(&shard, npc);
    assert_stands(
        &shard,
        npc,
        5,
        "only the inverted condition should stop the script",
    );
    assert_eq!(runs_of(&shard, ScriptTable::QuestStart, ACCEPT_SCRIPT), 0);
    let rows = shard.query_rows(&format!(
        "SELECT failed FROM game_character_quest WHERE character_guid = {CHARACTER} AND quest_entry = {QUEST}"
    ));
    assert_eq!(rows[0]["failed"], "true");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn script_guards_see_missing_inserted_and_replaced_saved_variables() {
    let (shard, npc) = stage("quest-script-variable");
    quest_scripts(&shard, ACCEPT_SCRIPT, 0);
    for (id, value) in [(1630, 0), (1631, 1)] {
        shard.insert_row(
            "game_gossip_condition",
            &[
                ("condition_id", &id),
                ("kind", &11),
                ("value_1", &30050),
                ("value_2", &value),
                ("value_3", &value),
            ],
        );
    }
    let steps = "0,0,0,source>source,failure-policy:continue\
                 ~0,0,1,source>source,skip-unless:1630\
                 ~0,0,2,source>source,set-variable:30050:2\
                 ~0,0,3,source>source,skip-unless:1631\
                 ~0,0,4,source>source,set-variable:30050:0\
                 ~0,0,5,source>source,skip-unless:1631\
                 ~0,0,6,source>source,set-variable:30050:3\
                 ~0,0,7,source>source,skip-unless:1630\
                 ~0,0,8,source>source,set-stand-state:5";
    load_scripts(
        &shard,
        &[(ScriptTable::QuestStart, ACCEPT_SCRIPT, steps.into())],
    );
    accept(&shard, npc);
    assert_stands(&shard, npc, 5, "the final zero check failed");
    let rows = shard.query_rows("SELECT value FROM game_saved_variable WHERE variable_id = 30050");
    assert_eq!(rows[0]["value"], "0");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_group_escort_keeps_its_player_and_a_zone_script_flags_the_player() {
    let (shard, npc) = stage("quest-script-escort-zone");
    quest_scripts(&shard, ACCEPT_SCRIPT, 0);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET zone_id = 1637, unit_flags = 0 WHERE guid = {CHARACTER}"
    ));
    load_scripts(
        &shard,
        &[
            (
                ScriptTable::QuestStart,
                ACCEPT_SCRIPT,
                format!(
                    "0,0,0,source>selected,start-for-all:{SUMMON_SCRIPT}:group:0:0\
                     ~0,0,1,source>source,start-for-all:{OPTION_SCRIPT}:zone:1637:0"
                ),
            ),
            (
                ScriptTable::Generic,
                SUMMON_SCRIPT,
                "0,0,0,source>source,failure-policy:abort\
                 ~0,0,1,source>selected,follow-escort:1"
                    .into(),
            ),
            (
                ScriptTable::Generic,
                OPTION_SCRIPT,
                "0,0,0,source>selected,set-pvp:1".into(),
            ),
        ],
    );
    accept(&shard, npc);
    let escort = format!(
        "SELECT target_guid, escort_guid FROM game_creature_script_follow WHERE creature_guid = {npc}"
    );
    assert!(poll_until(POLL_TIMEOUT, || shard
        .query_rows(&escort)
        .first()
        .is_some_and(
            |row| row["target_guid"] == CHARACTER && row["escort_guid"] == CHARACTER
        )));
    let flags = format!("SELECT unit_flags FROM game_world_entity WHERE guid = {CHARACTER}");
    assert!(poll_until(POLL_TIMEOUT, || {
        let bits = shard.query_rows(&flags)[0]["unit_flags"]
            .parse::<u32>()
            .unwrap();
        bits & lyracore_shared::constants::unit_flags::PVP != 0
    }));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn area_scripts_queue_each_nearby_source_with_the_quest_target() {
    let (shard, npc) = stage("quest-script-area");
    let entry = SCENARIO_QUESTGIVER_ENTRY.to_string();
    for offset in ["4.0", "50.0"] {
        shard.assert_call("debug_spawn_at_feet", &[CHARACTER, &entry, offset]);
    }
    quest_scripts(&shard, ACCEPT_SCRIPT, 0);
    load_scripts(
        &shard,
        &[
            (
                ScriptTable::QuestStart,
                ACCEPT_SCRIPT,
                format!(
                    "0,0,0,source>optional-selected,start-for-all:{SUMMON_SCRIPT}:2:{entry}:10"
                ),
            ),
            (
                ScriptTable::Generic,
                SUMMON_SCRIPT,
                format!("{}~60000,0,2,source>source,set-stand-state:0", stand(3)),
            ),
        ],
    );
    accept(&shard, npc);
    assert_stands(&shard, npc, 3, "the origin should run its own child script");
    let runs = shard.query_rows(&format!(
        "SELECT source_guid, selected_guid, parent_run_id FROM game_creature_ai_relay_run WHERE relay_id = {SUMMON_SCRIPT}"
    ));
    assert_eq!(runs.len(), 2);
    for row in &runs {
        assert_eq!(row["selected_guid"], CHARACTER);
        assert_eq!(row["parent_run_id"], "0");
        let guid = row["source_guid"].parse().unwrap();
        assert_stands(
            &shard,
            guid,
            3,
            "each matching source should run the script",
        );
    }
    assert_ne!(runs[0]["source_guid"], runs[1]["source_guid"]);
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
fn a_missing_summon_template_does_not_leave_an_object_or_abort_the_reward() {
    let (shard, npc) = stage("quest-script-missing-template");
    quest_scripts(&shard, ACCEPT_SCRIPT, REWARD_SCRIPT);
    // Loading validates the dependency. Lose it only after the script is resident.
    shard.insert_row(
        "game_gameobject_template",
        &[("entry", &141980), ("type_id", &5)],
    );
    load_scripts(
        &shard,
        &[(
            ScriptTable::QuestEnd,
            REWARD_SCRIPT,
            "0,0,0,source>source,failure-policy:continue\
         ~0,0,1,source>optional-selected,summon-object:141980:300:0:-2:0:0\
         ~0,0,2,source>optional-selected,set-stand-state:7"
                .into(),
        )],
    );
    shard.assert_sql("DELETE FROM game_gameobject_template WHERE entry = 141980");
    shard.assert_call("debug_grant_quest", &[CHARACTER, &QUEST.to_string()]);
    shard.assert_call(
        "debug_turn_in_quest",
        &[CHARACTER, &npc.to_string(), &QUEST.to_string(), "0"],
    );

    assert_stands(&shard, npc, 7, "the script stopped at a missing template");
    assert!(shard
        .query_rows("SELECT guid FROM game_gameobject WHERE template_entry = 141980")
        .is_empty());
    assert!(shard
        .query_rows("SELECT guid FROM game_script_object")
        .is_empty());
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
    install_greeting(&shard);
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

fn install_greeting(shard: &Standalone) {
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
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn quest_hello_runs_the_greeting_for_gossip_and_lists_but_skips_a_single_quest() {
    const QUEST_HELLO: u32 = 0x184;
    const LIST: u16 = 0x185;
    const DETAILS: u16 = 0x188;
    let (shard, npc) = stage("quest-gossip-hello");
    install_greeting(&shard);
    let steps = format!(
        "{}~60000,0,3,source>optional-selected,set-stand-state:8",
        stand(5)
    );
    load_scripts(&shard, &[(ScriptTable::Gossip, GREETING_SCRIPT, steps)]);
    let mut wire = shard.connect_reducers(&["SELECT * FROM game_native_packet"]);
    wire.call("native_world_open", json!([42])).unwrap();
    wire.call("debug_native_enter_world", json!([1])).unwrap();
    wire.drain_packets();
    let mut hello = |extra: u32| {
        shard.assert_sql(&format!(
            "UPDATE game_world_entity SET npc_flags = {} WHERE guid = {npc}",
            npc_flags::QUESTGIVER | extra
        ));
        wire.call(
            "native_world_receive",
            json!([QUEST_HELLO, npc.to_le_bytes().to_vec()]),
        )
        .unwrap()
        .packets()
        .iter()
        .filter_map(|packet| packet.opcode)
        .filter(|opcode| [LIST, DETAILS, GOSSIP_MESSAGE].contains(opcode))
        .collect::<Vec<_>>()
    };
    assert_eq!(hello(0), [DETAILS]);
    assert_eq!(runs_of(&shard, ScriptTable::Gossip, GREETING_SCRIPT), 0);
    assert_eq!(hello(npc_flags::GOSSIP), [GOSSIP_MESSAGE]);
    assert_eq!(runs_of(&shard, ScriptTable::Gossip, GREETING_SCRIPT), 1);
    assert_eq!(hello(npc_flags::VENDOR), [GOSSIP_MESSAGE]);
    shard.insert_row(
        "game_quest_template",
        &[
            ("entry", &(QUEST + 1)),
            ("min_level", &1),
            ("quest_level", &1),
            ("title", &"Second quest"),
        ],
    );
    shard.insert_row(
        "game_creature_quest",
        &[
            ("id", &(QUEST + 2)),
            ("creature_entry", &SCENARIO_QUESTGIVER_ENTRY),
            ("quest_entry", &(QUEST + 1)),
            ("role", &0),
        ],
    );
    let before = runs_of(&shard, ScriptTable::Gossip, GREETING_SCRIPT);
    assert_eq!(hello(0), [LIST]);
    assert_eq!(
        runs_of(&shard, ScriptTable::Gossip, GREETING_SCRIPT),
        before + 1
    );
    shard.assert_sql(&format!(
        "DELETE FROM game_creature_quest WHERE creature_entry = {SCENARIO_QUESTGIVER_ENTRY}"
    ));
    assert_eq!(hello(0), [GOSSIP_MESSAGE]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_hello_that_only_teaches_a_flight_path_starts_no_greeting_script() {
    const NODE: u32 = 5_117_300;
    let (shard, npc) = stage("gossip-script-taxi-hello");
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET movement_flags = 0, unit_flags = 0 WHERE guid = {CHARACTER}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET npc_flags = {} WHERE guid = {npc}",
        npc_flags::GOSSIP | npc_flags::TAXI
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
    shard.assert_sql(&format!(
        "UPDATE game_taxi_node SET in_taxi_network = false WHERE map_id = {}",
        at["map_id"]
    ));
    shard.insert_row(
        "game_taxi_node",
        &[
            ("id", &NODE),
            ("client_node_id", &100),
            ("map_id", &at["map_id"].parse::<u32>().unwrap()),
            ("x", &coordinate("x")),
            ("y", &(coordinate("y") + 1.0)),
            ("z", &coordinate("z")),
            ("name", &"Greeting fixture"),
            ("mount_display_alliance", &1147),
            ("own_mount_alliance", &false),
            ("own_mount_horde", &false),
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

    // The quest relation alone cannot keep the menu open without the quest giver flag.
    assert!(hello().is_empty(), "no usable node or visible quest");
    assert_eq!(runs_of(&shard, ScriptTable::Gossip, GREETING_SCRIPT), 0);

    shard.assert_sql(&format!(
        "UPDATE game_taxi_node SET own_mount_alliance = true, own_mount_horde = true \
         WHERE id = {NODE}"
    ));
    assert_eq!(
        hello(),
        [NEW_TAXI_PATH],
        "the first usable node only teaches"
    );
    assert_eq!(runs_of(&shard, ScriptTable::Gossip, GREETING_SCRIPT), 0);

    assert_eq!(hello(), [GOSSIP_MESSAGE]);
    assert_eq!(runs_of(&shard, ScriptTable::Gossip, GREETING_SCRIPT), 1);

    shard.assert_sql(&format!(
        "UPDATE game_taxi_node SET in_taxi_network = false WHERE id = {NODE}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET npc_flags = {} WHERE guid = {npc}",
        npc_flags::GOSSIP | npc_flags::TAXI | npc_flags::QUESTGIVER
    ));
    assert_eq!(
        hello(),
        [GOSSIP_MESSAGE],
        "a visible quest keeps the menu open"
    );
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
    const STAYING_MS: u32 = 600_000;
    let (shard, npc) = stage("quest-script-summons");
    let [staying, timed] = script_summons(
        &shard,
        npc,
        [
            Summon::new(STAYING_MS, "timed-or-dead"),
            Summon::new(2_000, "timed"),
        ],
        &[],
    );
    shard.assert_call("debug_kill_creature", &[CHARACTER, &staying]);

    assert!(
        poll_until(POLL_TIMEOUT, || dead(&shard, &timed).is_none()),
        "the timed summon outlived its time"
    );
    // A normal corpse lasts five minutes, half the summon's own lifetime.
    assert!(
        poll_until(POLL_TIMEOUT, || expiries(&shard, STAYING_MS).iter().any(
            |row| { (290_000..=300_000).contains(&row["remaining_ms"].parse::<u32>().unwrap()) }
        )),
        "the dead summon never took the corpse time"
    );
    assert_eq!(
        dead(&shard, &staying),
        Some(true),
        "the dead summon lost its corpse"
    );
}

// vmangos CORPSE_DESPAWN, CORPSE_TIMED_DESPAWN and DEAD_DESPAWN count no time while alive.
#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_summon_with_no_time_lives_until_it_dies_and_then_keeps_the_corpse_its_type_says() {
    let (shard, npc) = stage("quest-script-summon-death-types");
    let [at_death, corpse_timed, with_corpse, clock] = script_summons(
        &shard,
        npc,
        [
            Summon::new(1_000, "at-death"),
            Summon::new(8_000, "corpse-timed"),
            Summon::new(1_500, "with-corpse"),
            Summon::new(4_000, "timed"),
        ],
        &[],
    );
    assert!(
        poll_until(POLL_TIMEOUT, || dead(&shard, &clock).is_none()),
        "the timed summon outlived its time"
    );
    for summon in [&at_death, &corpse_timed, &with_corpse] {
        assert_eq!(
            dead(&shard, summon),
            Some(false),
            "a summon counted a time its type does not count while it lives"
        );
        shard.assert_call("debug_kill_creature", &[CHARACTER, summon]);
    }

    assert!(
        poll_until(POLL_TIMEOUT, || dead(&shard, &at_death).is_none()),
        "CORPSE_DESPAWN kept a corpse"
    );
    assert_eq!(
        dead(&shard, &corpse_timed),
        Some(true),
        "CORPSE_TIMED_DESPAWN lost its corpse before its time"
    );
    assert!(
        poll_until(POLL_TIMEOUT, || dead(&shard, &corpse_timed).is_none()),
        "CORPSE_TIMED_DESPAWN outlived its time after death"
    );
    assert_eq!(
        dead(&shard, &with_corpse),
        Some(true),
        "DEAD_DESPAWN left before its corpse did"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_manual_summon_stays_until_its_script_despawns_it_and_a_timed_death_one_dies() {
    let (shard, npc) = stage("quest-script-summon-manual");
    let despawn_later = (
        ScriptTable::Generic,
        SUMMON_SCRIPT,
        "0,0,0,source>source,failure-policy:continue\
         ~10000,0,1,source>optional-selected,despawn-source:0"
            .to_owned(),
    );
    let [manual, timed_death, clock] = script_summons(
        &shard,
        npc,
        [
            Summon {
                script: SUMMON_SCRIPT,
                ..Summon::new(2_000, "manual")
            },
            Summon::new(2_500, "timed-death"),
            Summon::new(4_000, "timed"),
        ],
        &[despawn_later],
    );

    assert!(
        poll_until(POLL_TIMEOUT, || dead(&shard, &clock).is_none()),
        "the timed summon outlived its time"
    );
    assert_eq!(
        dead(&shard, &manual),
        Some(false),
        "a manual summon left at its despawn delay"
    );
    assert!(
        poll_until(POLL_TIMEOUT, || dead(&shard, &timed_death) == Some(true)),
        "the summon did not die at its time and keep its corpse"
    );
    assert!(
        poll_until(POLL_TIMEOUT, || dead(&shard, &manual).is_none()),
        "the script's despawn left the manual summon in the world"
    );
    assert!(expiries(&shard, 2_000).is_empty());
}

// vmangos `Unit::HandleEmote`: emote 0 clears UNIT_NPC_EMOTESTATE.
#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_script_emote_of_zero_clears_the_state_a_creature_holds() {
    const WORKING: u32 = 69;
    let (shard, npc) = stage("quest-script-emote-clear");
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET emote_state = {WORKING} WHERE guid = {npc}"
    ));
    quest_scripts(&shard, ACCEPT_SCRIPT, 0);
    load_scripts(
        &shard,
        &[(
            ScriptTable::QuestStart,
            ACCEPT_SCRIPT,
            "0,0,0,source>source,failure-policy:continue\
             ~0,0,1,source>optional-selected,emote:0"
                .to_owned(),
        )],
    );

    accept(&shard, npc);

    assert!(
        poll_until(POLL_TIMEOUT, || shard.query_rows(&format!(
            "SELECT emote_state FROM game_world_entity WHERE guid = {npc}"
        ))[0]["emote_state"]
            == "0"),
        "the creature kept its emote state"
    );
}

// vmangos d9173eca Map::FindScriptInitialTargets keeps resolving the static guid in DEAD.
#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_hidden_source_summons_and_its_script_continues_on_the_respawn() {
    let (shard, npc) = stage("quest-script-hidden-source");
    quest_scripts(&shard, ACCEPT_SCRIPT, 0);
    let at = shard
        .query_rows(&format!(
            "SELECT x, y, z FROM game_world_entity WHERE guid = {npc}"
        ))
        .remove(0);
    let steps = format!(
        "0,0,0,source>source,failure-policy:abort\
         ~0,0,1,source>optional-selected,despawn-source:0:60\
         ~0,0,2,source>optional-selected,summon:{SCENARIO_QUESTGIVER_ENTRY}:37000:0:0:{}:{}:{}:0:timed:0:0:0:0:0:0\
         ~0,0,3,source>optional-selected,respawn-creature:0\
         ~4000,0,4,source>optional-selected,set-stand-state:7",
        at["x"],at["y"],at["z"]
    );
    load_scripts(&shard, &[(ScriptTable::QuestStart, ACCEPT_SCRIPT, steps)]);
    accept(&shard, npc);
    assert!(poll_until(POLL_TIMEOUT, || expiries(&shard, 37000).len() == 1));
    assert!(poll_until(POLL_TIMEOUT, || dead(&shard, &npc.to_string())
        == Some(false)
        && stand_state(&shard, npc) == 7));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn command_71_recreates_a_manual_summon_and_keeps_its_script() {
    let (shard, npc) = stage("quest-script-respawn-manual");
    let child = (
        ScriptTable::Generic,
        SUMMON_SCRIPT,
        "0,0,0,source>source,failure-policy:abort\
         ~0,0,1,source>optional-selected,set-stand-state:7\
         ~0,0,2,source>optional-selected,respawn-creature:1\
         ~3000,0,3,source>optional-selected,set-stand-state:1"
            .to_owned(),
    );
    let [guid] = script_summons(
        &shard,
        npc,
        [Summon {
            script: SUMMON_SCRIPT,
            ..Summon::new(60000, "manual")
        }],
        &[child],
    );
    let id = guid.parse().unwrap();
    assert!(poll_until(POLL_TIMEOUT, || dead(&shard, &guid)
        == Some(false)
        && stand_state(&shard, id) == 0));
    assert_stands(
        &shard,
        id,
        1,
        "the same script must continue after JUST_ALIVED",
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn only_a_new_host_runtime_clears_an_untimed_temporary_summon() {
    let (shard, npc) = stage("quest-script-host-runtime");
    shard.assert_call("native_vendor_stock_runtime", &["91"]);
    let [guid] = script_summons(&shard, npc, [Summon::new(0, "with-corpse")], &[]);
    shard.assert_call("native_vendor_stock_runtime", &["91"]);
    assert_eq!(dead(&shard, &guid), Some(false));
    shard.assert_call("native_vendor_stock_runtime", &["92"]);
    assert_eq!(dead(&shard, &guid), None);
    assert!(expiries(&shard, 0).is_empty());
}

fn scripted_quest_session(shard: &Standalone) -> support::ReducerConnection {
    let mut wire = shard.connect_reducers(&["SELECT * FROM game_native_packet"]);
    wire.call("native_world_open", json!([42])).unwrap();
    wire.call("debug_native_enter_world", json!([1])).unwrap();
    wire.drain_packets();
    wire
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_quest_emote_names_its_creature_and_addresses_the_character() {
    let (shard, npc) = stage("quest-script-addressed-emote");
    let mut wire = scripted_quest_session(&shard);
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    shard.insert_row(
        "game_creature_ai_broadcast_text",
        &[("id", &1330), ("male_text", &"%s nods."), ("chat_type", &2)],
    );
    quest_scripts(&shard, ACCEPT_SCRIPT, 0);
    load_scripts(
        &shard,
        &[(
            ScriptTable::QuestStart,
            ACCEPT_SCRIPT,
            "0,0,0,source>source,failure-policy:abort~0,0,1,source>selected,talk:1330".into(),
        )],
    );
    accept(&shard, npc);
    let result = wire.call("debug_advance_roll_batch", json!([1])).unwrap();
    let body = &result
        .packets()
        .iter()
        .find(|p| p.opcode == Some(150) && p.body[0] == 13)
        .expect("monster emote")
        .body;
    let name_len = u32::from_le_bytes(body[5..9].try_into().unwrap()) as usize;
    let name = &shard.query_rows(&format!(
        "SELECT name FROM game_creature_template WHERE entry = {SCENARIO_QUESTGIVER_ENTRY}"
    ))[0]["name"];
    assert_eq!(&body[9..9 + name_len], format!("{name}\0").as_bytes());
    assert_eq!(&body[9 + name_len..17 + name_len], &1u64.to_le_bytes());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_delayed_quest_event_credits_at_the_next_game_second() {
    let (shard, npc) = stage("quest-script-game-second");
    let mut wire = scripted_quest_session(&shard);
    shard.assert_call("debug_start_virtual_clock", &["1800000000650000"]);
    shard.insert_row(
        "game_quest_event_requirement",
        &[("id", &QUEST), ("quest_entry", &QUEST)],
    );
    quest_scripts(&shard, ACCEPT_SCRIPT, 0);
    // The same one-second command as Mist's map-event success script 93801.
    load_scripts(&shard, &[(ScriptTable::QuestStart, ACCEPT_SCRIPT,
        format!("0,0,0,source>source,failure-policy:continue~1000,0,1,source>optional-selected,creature-control:script-quest-event:{QUEST}:80:1"))]);
    accept(&shard, npc);
    let mut completions = |ticks: u32| {
        wire.call("debug_advance_roll_batch", json!([ticks]))
            .unwrap()
            .packets()
            .iter()
            .filter(|packet| packet.opcode == Some(408) && packet.body == QUEST.to_le_bytes())
            .count()
    };
    assert_eq!(completions(6), 0);
    assert_eq!(completions(1), 1);
    assert_eq!(completions(20), 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_scripted_departure_into_an_unloaded_grid_returns_the_actor_for_later_commands() {
    let (shard, npc) = stage("quest-script-unloaded-grid");
    let mut wire = scripted_quest_session(&shard);
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    let position = format!("SELECT x, y, z FROM game_world_entity WHERE guid = {npc}");
    let home = shard.query_rows(&position);
    let x = home[0]["x"].parse::<f32>().unwrap() + 10000.0;
    let (y, z) = (&home[0]["y"], &home[0]["z"]);
    quest_scripts(&shard, ACCEPT_SCRIPT, 0);
    // The same timed walk, turn and change of gait as Mist's success script 93801.
    load_scripts(
        &shard,
        &[(
            ScriptTable::QuestStart,
            ACCEPT_SCRIPT,
            format!(
                "0,0,0,source>source,failure-policy:continue\
            ~0,0,1,source>optional-selected,move-inform:0:walk:{x}:{y}:{z}:4.3:1082:straight\
            ~2000,0,2,source>optional-selected,face-orientation:2.86234\
            ~3000,0,3,source>optional-selected,set-run:1\
            ~3000,1,4,source>optional-selected,set-run:1"
            ),
        )],
    );
    accept(&shard, npc);
    let mut packed_npc = Vec::new();
    lyracore_protocol::codec::write_packed_guid_u64(&mut packed_npc, npc);
    let mut durations = Vec::new();
    let mut runs = 0;
    for ticks in [1, 20, 20, 20] {
        wire.call("debug_advance_roll_batch", json!([ticks]))
            .unwrap();
        for packet in wire.drain_packets() {
            match packet.opcode {
                Some(221) if packet.body.starts_with(&packed_npc) => {
                    let body = &packet.body;
                    let kind = packed_npc.len() + 12 + 4;
                    assert_eq!(body[kind], 4);
                    let start = kind + 1 + 4 + 4;
                    durations.push(u32::from_le_bytes(
                        body[start..start + 4].try_into().unwrap(),
                    ));
                }
                Some(170) => assert_ne!(packet.body, npc.to_le_bytes()),
                Some(781) if packet.body == packed_npc => runs += 1,
                _ => {}
            }
        }
    }
    assert_eq!(durations, [1083, 1]);
    assert_eq!(runs, 1);
    assert_eq!(shard.query_rows(&position), home);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_long_script_move_inherits_walk_and_reaches_the_destination() {
    let (shard, npc) = stage("quest-long-path");
    let mut wire = scripted_quest_session(&shard);
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    let home = shard.query_rows(&format!(
        "SELECT x,y,z FROM game_world_entity WHERE guid = {npc}"
    ));
    let x = home[0]["x"].parse::<f32>().unwrap() + 4096.0;
    let (y, z) = (&home[0]["y"], &home[0]["z"]);
    quest_scripts(&shard, ACCEPT_SCRIPT, 0);
    load_scripts(&shard,&[(ScriptTable::QuestStart,ACCEPT_SCRIPT,format!(
        "0,0,0,source>source,failure-policy:continue~0,0,1,source>optional-selected,move-inform:0:inherit:{x}:{y}:{z}:none:4000:path"
    ))]);
    accept(&shard, npc);
    wire.call("debug_advance_roll_batch", json!([1])).unwrap();
    let mut packed = Vec::new();
    lyracore_protocol::codec::write_packed_guid_u64(&mut packed, npc);
    let packets = wire.drain_packets();
    let body = &packets
        .iter()
        .find(|p| p.opcode == Some(221) && p.body.starts_with(&packed))
        .expect("script spline")
        .body;
    let kind = packed.len() + 16;
    let word = |at: usize| u32::from_le_bytes(body[at..at + 4].try_into().unwrap());
    assert_eq!(body[kind], 0);
    assert_eq!(word(kind + 1), 0);
    assert_eq!(word(kind + 5), 4001);
    assert_eq!(word(kind + 9), 1);
    assert_eq!(f32::from_bits(word(kind + 13)), x);
}
