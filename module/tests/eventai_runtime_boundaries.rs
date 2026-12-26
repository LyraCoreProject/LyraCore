mod support;

use lyracore_package_delta::fixture_ids::{FLIGHT_MASTER_ENTRY, TEST_WOLF_ENTRY};
use lyracore_shared::guid;
use support::{poll_until, Standalone, POLL_TIMEOUT};

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn empty_relay_catalogue_and_spell_guardian_cleanup_apply_through_real_reducers() {
    let mut standalone = Standalone::start("eventai-runtime-boundaries");
    standalone.publish_module();
    standalone.assert_call("claim_operator", &[]);
    standalone.assert_call("debug_verify_eventai_spell_guardian_cleanup", &[]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_old_script_catalogue_goes_with_its_last_run_or_at_a_shard_start() {
    let mut standalone = Standalone::start("eventai-catalogue-reap");
    standalone.publish_module();
    standalone.assert_call("claim_operator", &[]);
    standalone.assert_call("debug_verify_relay_catalogue_reap", &[]);

    let left = "SELECT id FROM game_creature_ai_relay_definition WHERE relay_id = 90106";
    assert_eq!(standalone.query_rows(left).len(), 1);
    standalone.assert_sql(
        "UPDATE game_creature_ai_relay_definition SET current = false WHERE relay_id = 90106",
    );
    standalone.start_shard_again();
    assert!(standalone.query_rows(left).is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn obsolete_callbacks_leave_replacement_summons_and_living_summons_expire_naturally() {
    let mut standalone = Standalone::start("eventai-summon-expiry-boundaries");
    standalone.publish_module();
    standalone.assert_call("claim_operator", &[]);
    standalone.assert_call("debug_verify_eventai_summon_expiry", &[]);

    let natural = standalone
        .query_rows(
            "SELECT creature_guid FROM game_creature_ai_summon_expiry WHERE lifetime_ms = 5000",
        )
        .remove(0)["creature_guid"]
        .clone();
    assert_eq!(
        standalone
            .query_rows(&format!(
                "SELECT guid FROM game_world_entity WHERE guid = {natural}"
            ))
            .len(),
        1,
        "the living summon must be observable before its allowed lifetime ends"
    );
    assert!(
        poll_until(POLL_TIMEOUT, || standalone
            .query_rows(&format!(
                "SELECT guid FROM game_world_entity WHERE guid = {natural}"
            ))
            .is_empty()),
        "the disengaged summon did not expire after its allowed lifetime"
    );
    assert!(standalone
        .query_rows(&format!(
            "SELECT * FROM game_creature_ai_summon_expiry WHERE creature_guid = {natural}"
        ))
        .is_empty());
    assert!(standalone
        .query_rows(&format!(
            "SELECT * FROM game_creature_ai_summon_origin WHERE creature_guid = {natural}"
        ))
        .is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_eventai_spawn_changes_the_source_creatures_gossip_menu() {
    let mut shard = Standalone::start("eventai-gossip-menu");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    shard.insert_row(
        "game_gossip_menu_profile",
        &[("menu_id", &6931), ("text_id", &8218)],
    );
    let definition = lyracore_shared::eventai::encode_definition(
        &format!("entry:{FLIGHT_MASTER_ENTRY}"),
        "1,spawn,100,4294967295,once,all,ordinary,set-gossip-menu:6931",
    );
    shard.assert_call(
        "import_creature_ai_definitions",
        &[&serde_json::to_string(&definition).unwrap()],
    );
    shard.assert_call(
        "debug_spawn_at_feet",
        &["1", &FLIGHT_MASTER_ENTRY.to_string(), "2"],
    );
    let overrides = shard.query_rows(
        "SELECT creature_guid FROM game_creature_gossip_menu_override WHERE menu_id = 6931",
    );
    assert_eq!(overrides.len(), 1);
    let guid = &overrides[0]["creature_guid"];
    let source = shard.query_rows(&format!(
        "SELECT entry FROM game_world_entity WHERE guid = {guid}"
    ));
    assert_eq!(source[0]["entry"], FLIGHT_MASTER_ENTRY.to_string());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn summon_death_precedes_owner_notification_and_despawn_has_its_own_edge() {
    use lyracore_shared::eventai::encode_definition;

    let mut shard = Standalone::start("eventai-summon-callbacks");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    let owner = encode_definition(
        &format!("entry:{FLIGHT_MASTER_ENTRY}"),
        &format!(
            "1,spawn,100,4294967295,once,all,ordinary,spawn-at-actor:{TEST_WOLF_ENTRY}:self:0:at-death~\
             2,summoned-death:{TEST_WOLF_ENTRY},100,4294967295,once,all,ordinary,set-variable:901:2~\
             3,summoned-despawn:{TEST_WOLF_ENTRY},100,4294967295,once,all,ordinary,set-variable:902:1"
        ),
    );
    let wolf = encode_definition(
        &format!("entry:{TEST_WOLF_ENTRY}"),
        "1,death:always,100,4294967295,once,all,ordinary,set-variable:901:1+set-variable:903:1",
    );
    shard.assert_call(
        "import_creature_ai_definitions",
        &[&serde_json::to_string(&format!("{owner}\n{wolf}")).unwrap()],
    );
    shard.assert_call(
        "debug_spawn_at_feet",
        &["1", &FLIGHT_MASTER_ENTRY.to_string(), "2"],
    );
    let summon = shard
        .query_rows(
            "SELECT creature_guid FROM game_creature_ai_summon_expiry WHERE lifetime_ms = 0",
        )
        .remove(0)["creature_guid"]
        .clone();
    let value = |id: u32| {
        shard
            .query_rows(&format!(
                "SELECT * FROM game_saved_variable WHERE variable_id = {id}"
            ))
            .first()
            .map(|row| row["value"].clone())
    };
    assert_eq!(value(902), None);
    shard.assert_call("debug_kill_creature", &["1", &summon]);
    assert_eq!(value(903).as_deref(), Some("1"), "wolf death did not run");
    assert_eq!(value(901).as_deref(), Some("2"), "owner must write last");
    assert!(poll_until(POLL_TIMEOUT, || value(902).as_deref() == Some("1")));
}

// vmangos CreatureEventAI runs the summon script command, which names its own TempSummonType.
#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_eventai_summon_keeps_the_despawn_type_its_instruction_names() {
    let mut standalone = Standalone::start("eventai-summon-type");
    standalone.publish_module();
    standalone.assert_call("claim_operator", &[]);
    standalone.assert_call("debug_spawn_player_entity", &["1"]);
    // With no time, the unnamed type would remove the summon at its first check.
    let rules = format!(
        "1,spawn,100,4294967295,once,all,ordinary,\
         spawn-at-actor:{TEST_WOLF_ENTRY}:self:0:with-corpse"
    );
    standalone.assert_call(
        "import_creature_ai_definitions",
        &[
            &serde_json::to_string(&lyracore_shared::eventai::encode_definition(
                &format!("entry:{FLIGHT_MASTER_ENTRY}"),
                &rules,
            ))
            .unwrap(),
        ],
    );
    standalone.assert_call(
        "debug_spawn_at_feet",
        &["1", &FLIGHT_MASTER_ENTRY.to_string(), "2"],
    );
    let expiry = || {
        standalone.query_rows(
            "SELECT creature_guid, remaining_ms FROM game_creature_ai_summon_expiry \
             WHERE lifetime_ms = 0",
        )
    };
    let summon = expiry().remove(0)["creature_guid"].clone();
    let dead = || {
        standalone
            .query_rows(&format!(
                "SELECT dead FROM game_world_entity WHERE guid = {summon}"
            ))
            .first()
            .map(|row| row["dead"] == "true")
    };
    assert_eq!(dead(), Some(false));

    standalone.assert_call("debug_kill_creature", &["1", &summon]);

    // The corpse time starts counting, so a lifetime check has run and kept the summon.
    assert!(
        poll_until(POLL_TIMEOUT, || expiry()
            .iter()
            .any(|row| row["remaining_ms"] != "0")),
        "the dead summon never took the corpse time"
    );
    assert_eq!(dead(), Some(true), "the summon lost its corpse");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn delayed_scripts_continue_after_failure_and_abort_without_canceling_child_scripts() {
    let mut standalone = Standalone::start("eventai-script-failure");
    standalone.publish_module();
    standalone.assert_call("claim_operator", &[]);
    standalone.assert_call("debug_stage_script_failure_policies", &[]);
    let first = lyracore_package_delta::packed_creature_spawn_guid(TEST_WOLF_ENTRY, 1);
    let second = lyracore_package_delta::packed_creature_spawn_guid(TEST_WOLF_ENTRY, 2);
    let stand_state = |guid| {
        standalone
            .query_rows(&format!(
                "SELECT unit_bytes_1 FROM game_world_entity WHERE guid = {guid}"
            ))
            .first()
            .and_then(|row| row["unit_bytes_1"].parse::<u64>().ok())
            .map(|value| value & 0xff)
    };
    assert!(
        poll_until(POLL_TIMEOUT, || stand_state(first) == Some(3)),
        "a continued failure lost the delayed command"
    );
    assert_eq!(
        standalone.query_rows(&format!(
            "SELECT phase FROM game_creature_ai_state WHERE creature_guid = {first}"
        ))[0]["phase"],
        "30",
        "a refused delayed phase increment changed the phase"
    );
    assert!(poll_until(POLL_TIMEOUT, || standalone
        .query_rows("SELECT id FROM game_creature_ai_relay_run WHERE relay_id = 90102")
        .is_empty()));
    assert_ne!(
        stand_state(second),
        Some(4),
        "an aborted script ran its later command"
    );
    assert!(
        poll_until(POLL_TIMEOUT, || stand_state(second) == Some(8)),
        "aborting the parent canceled its delayed child"
    );
    assert!(standalone
        .query_rows("SELECT id FROM game_creature_ai_relay_run WHERE relay_id = 90102")
        .is_empty());
    assert!(standalone
        .query_rows("SELECT id FROM game_creature_ai_relay_run WHERE relay_id = 90103")
        .is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn delayed_speech_uses_the_authored_chat_override() {
    let mut shard = Standalone::start("script-speech-override");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.insert_row(
        "game_creature_ai_broadcast_text",
        &[("id", &5090099), ("male_text", &"Examining the patient.")],
    );
    let speech = shard.subscribe(&["SELECT * FROM game_chat_event_live WHERE chat_type = 2"]);
    shard.assert_call("debug_script_speech_override", &[]);
    assert!(poll_until(POLL_TIMEOUT, || support::event_rows(
        &speech,
        "game_chat_event_live"
    )
    .iter()
    .any(|row| row["message"] == "Examining the patient.")));
}

/// Runs one delayed script step at once with `source` and `selected` as its participants.
fn script_step(
    shard: &Standalone,
    participants: &str,
    instruction: &str,
    source: u64,
    selected: u64,
) {
    shard.assert_call(
        "debug_run_script_step",
        &[
            &format!("{participants:?}"),
            &format!("{instruction:?}"),
            &source.to_string(),
            &selected.to_string(),
        ],
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn delayed_interrupt_cancels_only_the_spell_still_in_the_generic_slot() {
    const ACTOR: &str = r#"{"guid":1,"ownership":null}"#;
    let wolf = guid::creature(TEST_WOLF_ENTRY, 1).to_string();
    let shard = {
        let mut shard = Standalone::start("script-delayed-interrupt");
        shard.publish_module();
        shard
    };
    shard.assert_call("claim_operator", &[]);
    shard.assert_sql("UPDATE game_character SET class = 8 WHERE guid = 1");
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    shard.assert_call("debug_learn_spell", &["1", "133"]);
    // A miss schedules no impact. Give both casts a guaranteed hit and at least 500s of flight.
    use lyracore_shared::spell::taxonomy::{CAST_FLAG_ALWAYS_HIT, CAST_FLAG_IGNORE_RESISTANCES};
    let flags = CAST_FLAG_ALWAYS_HIT | CAST_FLAG_IGNORE_RESISTANCES;
    shard.assert_sql(&format!(
        "UPDATE game_spell SET cast_time_ms = 0, gcd_ms = 0, cooldown_ms = 0, cost = 0, \
         speed_yps = 0.01, cast_flags = {flags} WHERE spell_id = 133",
    ));
    let in_flight = || {
        let mut ids: Vec<u64> = shard
            .query_rows("SELECT scheduled_id FROM game_pending_spell_impact WHERE caster_guid = 1")
            .iter()
            .map(|row| row["scheduled_id"].parse().unwrap())
            .collect();
        ids.sort_unstable();
        ids
    };
    let interrupt = |spell: u32, delayed: bool| {
        let suffix = if delayed { ":delayed" } else { "" };
        script_step(
            &shard,
            "source>source",
            &format!("interrupt-casts:{spell}{suffix}"),
            1,
            0,
        );
    };
    shard.assert_call("gw_cast_spell", &[ACTOR, "133", &wolf]);
    shard.assert_call("gw_cast_spell", &[ACTOR, "133", &wolf]);
    let launched = in_flight();
    assert_eq!(launched.len(), 2, "both Fireballs must still be travelling");

    // Without withDelayed the travelling spell keeps the generic slot.
    interrupt(133, false);
    assert_eq!(in_flight(), launched);
    // A filter for another spell leaves it as well.
    interrupt(2050, true);
    assert_eq!(in_flight(), launched);
    // withDelayed cancels the newer Fireball only: the older one left the slot when it was replaced.
    interrupt(133, true);
    assert_eq!(in_flight(), [launched[0]]);
    // The cancelled spell no longer holds the slot, so nothing else is cancelled.
    interrupt(0, true);
    assert_eq!(in_flight(), [launched[0]]);
    assert!(shard
        .query_rows("SELECT caster_guid FROM game_generic_launch WHERE caster_guid = 1")
        .is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_scripted_follow_holds_its_target_until_another_motion_replaces_it() {
    let wolf = guid::creature(TEST_WOLF_ENTRY, 1);
    let shard = {
        let mut shard = Standalone::start("script-follow");
        shard.publish_module();
        shard
    };
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    let follow = || {
        shard.query_rows(&format!(
            "SELECT target_guid, offset_yd, angle FROM game_creature_script_follow \
             WHERE creature_guid = {wolf}"
        ))
    };
    script_step(&shard, "source>optional-selected", "follow:3:1.5", wolf, 1);
    let rows = follow();
    assert_eq!(rows.len(), 1, "the wolf did not start to follow");
    assert_eq!(rows[0]["target_guid"], "1");
    assert_eq!(rows[0]["offset_yd"].parse::<f32>().unwrap(), 3.0);
    assert_eq!(rows[0]["angle"].parse::<f32>().unwrap(), 1.5);
    // MoveIdle replaces the follow.
    script_step(
        &shard,
        "source>optional-selected",
        "set-movement:stationary:inherit",
        wolf,
        1,
    );
    assert!(follow().is_empty(), "idle motion left the follow in place");
}
