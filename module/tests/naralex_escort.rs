mod support;

use lyracore_shared::constants::{gossip_option, npc_flags, unit_flags};
use lyracore_shared::eventai::{gossip_script_scope, ScriptTable};
use serde_json::json;
use support::{number, Standalone};

const MAP: u32 = 43;
const DISCIPLE: u32 = 3678;
const NARALEX: u32 = 3679;
const VIPER: u32 = 5755;
const START_MICROS: u64 = 1_800_000_000_000_000;

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_viper_in_combat_without_a_victim_attacks_the_disciple() {
    let mut shard = Standalone::start("naralex-escort-viper");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_start_virtual_clock", &[&START_MICROS.to_string()]);
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET map_id = {MAP}, x = -52.9, y = 269.8, z = -92.8 \
         WHERE guid = 1"
    ));
    shard.assert_call("debug_create_fixture_instance", &["1"]);
    let instance: u64 = number(
        &shard.query_rows("SELECT instance_id FROM game_world_entity WHERE guid = 1")[0],
        "instance_id",
    );
    assert_ne!(instance, 0);
    for entry in [DISCIPLE, NARALEX, VIPER] {
        shard.insert_row(
            "game_creature_template",
            &[
                ("entry", &entry),
                ("name", &"Escort fixture"),
                ("level", &20),
                ("health", &1000),
                ("faction_template", &35),
                ("npc_flags", &npc_flags::GOSSIP),
                ("scale", &1.0),
            ],
        );
    }
    let spawn = |entry: u32| {
        shard.assert_call("debug_spawn_at_feet", &["1", &entry.to_string(), "0"]);
        number::<u64>(
            &shard.query_rows(&format!(
                "SELECT guid FROM game_world_entity WHERE entry = {entry}"
            ))[0],
            "guid",
        )
    };
    let (disciple, naralex) = (spawn(DISCIPLE), spawn(NARALEX));
    shard.insert_row(
        "game_encounter_state",
        &[
            ("instance_id", &instance),
            ("encounter_id", &(0x8100_0000 | MAP << 8 | 4)),
            ("payload", &4),
        ],
    );
    shard.insert_row(
        "game_gossip_option",
        &[
            ("row_id", &1),
            ("entry", &DISCIPLE),
            ("text", &"Begin"),
            ("action", &gossip_option::GOSSIP),
        ],
    );
    shard.insert_row(
        "game_gossip_script",
        &[
            ("id", &1),
            ("scope", &gossip_script_scope::ENTRY_OPTION),
            ("owner", &1),
            ("script_id", &1),
        ],
    );
    let script = format!(
        "{},1;0,0,0,source>optional-selected,send-script-event:0:0",
        ScriptTable::Gossip as u8
    );
    shard.assert_call("debug_load_scripts", &[&json!(script).to_string()]);
    shard.assert_call(
        "debug_gossip_select",
        &[
            "1",
            &disciple.to_string(),
            "0",
            "1",
            "0",
            &gossip_option::GOSSIP.to_string(),
        ],
    );
    shard.assert_call("debug_advance_virtual_clock", &["1"]);

    let now_ms = START_MICROS / 1000;
    let tick = |step, due_ms, summons: &[u64]| {
        let row = &shard.query_rows("SELECT scheduled_id, life FROM game_naralex_escort")[0];
        let args = json!({
            "scheduled_id": number::<u64>(row, "scheduled_id"),
            "scheduled_at": {"Time": {"__timestamp_micros_since_unix_epoch__": START_MICROS}},
            "instance": instance,
            "actor": disciple,
            "life": number::<u64>(row, "life"),
            "starter": 1,
            "naralex": naralex,
            "step": step,
            "due_ms": due_ms,
            "potion_ms": now_ms + 5000,
            "sleep_left_ms": 5000,
            "checked_ms": now_ms,
            "summons": summons,
        });
        shard.assert_call("advance_naralex", &[&args.to_string()]);
    };
    tick(json!({"Vipers": []}), now_ms, &[]);
    let vipers = shard.query_rows(&format!(
        "SELECT guid, x FROM game_world_entity WHERE entry = {VIPER}"
    ));
    let viper = vipers
        .iter()
        .find(|row| number::<f32>(row, "x") == -52.9)
        .map(|row| number::<u64>(row, "guid"))
        .expect("the wave summoned a viper next to the Disciple");
    let attack = format!("SELECT target_guid FROM game_melee_attack WHERE attacker_guid = {viper}");
    assert!(shard.query_rows(&attack).is_empty());
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET unit_flags = {} WHERE guid = {viper}",
        unit_flags::IN_COMBAT
    ));

    tick(json!({"WaitCast": []}), now_ms + 1000, &[viper]);

    let rows = shard.query_rows(&attack);
    assert_eq!(rows.len(), 1);
    assert_eq!(number::<u64>(&rows[0], "target_guid"), disciple);
}
