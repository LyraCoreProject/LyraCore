mod support;

use lyracore_package_delta::fixture_ids::{
    FIXTURE_MOUNT_SPELL, FIXTURE_REINS, LEARN_APPRENTICE_RIDING_SPELL_ID, RIDING_TRAINER_ENTRY,
    TEST_WOLF_ENTRY,
};
use lyracore_shared::constants::unit_flags;
use support::{
    actor, event_rows, fence_subscription, number, poll_until, subscribe_with_fence, Row,
    Standalone, POLL_TIMEOUT,
};

const RIDER: &str = "1";
const REINS: &str = "5090054";
const MOUNT: &str = "50310";
// `CastRefusalReason::Interrupted`, which the client reports as SPELL_FAILED_INTERRUPTED.
const INTERRUPTED: &str = "2";

fn fixture(name: &str) -> Standalone {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    shard.assert_call("debug_spawn_player_entity", &[RIDER]);
    shard.assert_call("debug_set_level", &[RIDER, "20"]);
    shard.assert_call("debug_set_money", &[RIDER, "1000"]);
    shard.assert_call("debug_grant_item", &[RIDER, REINS, "1"]);
    require_on_reins(&shard, 762, 75);
    shard
}

// A real mount item names its riding skill; the shared fixture reins stay a plain Item.
fn require_on_reins(shard: &Standalone, skill_line: u32, rank: u32) {
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET required_skill = {skill_line}, required_skill_rank = {rank} \
         WHERE entry = {FIXTURE_REINS}"
    ));
}

fn bind_session(shard: &Standalone) {
    let key = serde_json::to_string(&vec![7u8; 40]).unwrap();
    shard.assert_call(
        "establish_session",
        &[RIDER, &key, r#"{"__identity__":"0x1"}"#],
    );
}

fn reins(shard: &Standalone) -> Vec<Row> {
    shard.query_rows(&format!("SELECT guid, entry, owner_guid, slot, stack_count, durability, soulbound FROM game_item_instance WHERE owner_guid = 1 AND entry = {FIXTURE_REINS}"))
}

fn use_reins(shard: &Standalone) {
    let items = reins(shard);
    assert_eq!(items.len(), 1);
    assert!(
        poll_until(POLL_TIMEOUT, || shard
            .call("gw_use_item", &[&actor(RIDER), &items[0]["slot"]])
            .status
            .success()),
        "reusable reins must cast after the global cooldown"
    );
}

fn mount_auras(shard: &Standalone) -> Vec<Row> {
    shard.query_rows(&format!("SELECT id, target_guid, caster_guid, spell_id, effect_id, eff_kind, amount, eff_p0, eff_p1 FROM game_aura WHERE target_guid = 1 AND spell_id = {FIXTURE_MOUNT_SPELL}"))
}

fn assert_projection(shard: &Standalone, display: u32, speed_bp: u32) {
    let rows = shard.query_rows(
        "SELECT mount_display_id, run_speed_mult_bp FROM game_world_entity WHERE guid = 1",
    );
    assert_eq!(rows.len(), 1);
    assert_eq!(number::<u32>(&rows[0], "mount_display_id"), display);
    assert_eq!(number::<u32>(&rows[0], "run_speed_mult_bp"), speed_bp);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_untrained_mount_refusal_keeps_the_item_vitals_and_auras_unchanged() {
    let shard = fixture("mount-untrained");
    // Keep passive power regeneration out of the before and after snapshots.
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    shard.clear_schedule("game_creature_move_schedule");
    let items = reins(&shard);
    assert_eq!(items.len(), 1);
    let vitals = shard.query_rows(
        "SELECT power, money, mount_display_id, run_speed_mult_bp \
         FROM game_world_entity WHERE guid = 1",
    );
    let auras = shard.query_rows("SELECT id, target_guid, caster_guid, spell_id, effect_id, eff_kind, amount, eff_p0, eff_p1 FROM game_aura WHERE target_guid = 1");

    let refused = shard.call("gw_use_item", &[&actor(RIDER), &items[0]["slot"]]);
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&refused.stdout),
        String::from_utf8_lossy(&refused.stderr)
    );
    assert!(!refused.status.success(), "{text}");
    assert!(
        text.contains(lyracore_shared::item::ItemRefusal::NoProficiency.as_tag()),
        "{text}"
    );
    assert_eq!(reins(&shard), items);
    assert_eq!(
        shard.query_rows(
            "SELECT power, money, mount_display_id, run_speed_mult_bp \
             FROM game_world_entity WHERE guid = 1"
        ),
        vitals
    );
    assert_eq!(
        shard.query_rows("SELECT id, target_guid, caster_guid, spell_id, effect_id, eff_kind, amount, eff_p0, eff_p1 FROM game_aura WHERE target_guid = 1"),
        auras
    );
}

fn train_riding(shard: &Standalone) {
    shard.assert_call(
        "debug_spawn_at_feet",
        &[RIDER, &RIDING_TRAINER_ENTRY.to_string(), "5"],
    );
    let trainers = shard.query_rows(&format!(
        "SELECT guid FROM game_world_entity WHERE entry = {RIDING_TRAINER_ENTRY}"
    ));
    assert_eq!(trainers.len(), 1);
    shard.assert_call(
        "gw_trainer_buy",
        &[
            &actor(RIDER),
            &trainers[0]["guid"],
            &LEARN_APPRENTICE_RIDING_SPELL_ID.to_string(),
        ],
    );
    let riding = shard.query_rows(
        "SELECT current, max_rank FROM game_player_skill \
         WHERE character_guid = 1 AND skill_line = 762",
    );
    assert_eq!(riding.len(), 1);
    assert_eq!(riding[0]["current"], "75");
    assert_eq!(riding[0]["max_rank"], "75");
}

fn spawn_wolf_at_feet(shard: &Standalone) -> String {
    let previous_targets = shard.query_rows(&format!(
        "SELECT guid FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY}"
    ));
    shard.assert_call(
        "debug_spawn_at_feet",
        &[RIDER, &TEST_WOLF_ENTRY.to_string(), "5"],
    );
    let targets: Vec<_> = shard
        .query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY}"
        ))
        .into_iter()
        .filter(|target| {
            !previous_targets
                .iter()
                .any(|row| row["guid"] == target["guid"])
        })
        .collect();
    assert_eq!(targets.len(), 1);
    targets[0]["guid"].clone()
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn entering_combat_during_a_mount_cast_interrupts_it_at_once() {
    let shard = fixture("mount-combat-interrupt");
    shard.clear_schedule("game_creature_move_schedule");
    shard.clear_schedule("game_melee_schedule");
    train_riding(&shard);
    let wolf = spawn_wolf_at_feet(&shard);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET simulation_indexed = false WHERE guid = {wolf}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_spell SET cast_time_ms = 5000 WHERE spell_id = {FIXTURE_MOUNT_SPELL}"
    ));
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    let query = format!(
        "SELECT * FROM game_spell_cast_event_live WHERE caster_guid = 1 \
         AND spell_id = {FIXTURE_MOUNT_SPELL}"
    );
    let casts = subscribe_with_fence(&shard, &[query.as_str()]);

    use_reins(&shard);
    shard.assert_call(
        "debug_stage_virtual_spell_impact",
        &[&wolf, RIDER, "50", "50000"],
    );
    shard.assert_call("debug_advance_roll_batch", &["2"]);

    assert_ne!(rider_flags(&shard) & unit_flags::IN_COMBAT, 0);
    fence_subscription(&shard, &casts);
    let rows = event_rows(&casts, "game_spell_cast_event_live");
    let interrupts: Vec<_> = rows
        .iter()
        .filter(|row| row["is_interrupted"] == "true")
        .collect();
    assert_eq!(interrupts.len(), 1, "{rows:?}");
    assert_eq!(interrupts[0]["failure_reason"], INTERRUPTED);
    assert!(
        shard
            .query_rows("SELECT scheduled_id FROM game_pending_cast WHERE caster_guid = 1")
            .is_empty(),
        "100 ms into a 5 s cast, combat entry must already have removed it"
    );
    assert!(mount_auras(&shard).is_empty());
    assert_projection(&shard, 0, 10_000);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_rider_flagged_in_combat_without_threat_cannot_start_a_mount() {
    let shard = fixture("mount-combat-flag");
    train_riding(&shard);
    let flags = rider_flags(&shard);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET unit_flags = {}, combat_until_ms = {} WHERE guid = 1",
        flags | unit_flags::IN_COMBAT,
        u64::MAX
    ));
    assert!(shard
        .query_rows("SELECT id FROM game_threat WHERE source_guid = 1 OR creature_guid = 1")
        .is_empty());

    shard.assert_call("debug_learn_spell", &[RIDER, MOUNT]);
    assert!(
        poll_until(POLL_TIMEOUT, || {
            let refused = shard.call("debug_cast_spell", &[RIDER, MOUNT, "0"]);
            !refused.status.success()
                && String::from_utf8_lossy(&refused.stderr).contains("cannot be cast in combat")
        }),
        "the IN_COMBAT flag alone must refuse the mount cast start as affecting combat"
    );
    let items = reins(&shard);
    let refused = shard.call("gw_use_item", &[&actor(RIDER), &items[0]["slot"]]);
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&refused.stdout),
        String::from_utf8_lossy(&refused.stderr)
    );
    assert!(!refused.status.success(), "{text}");
    assert!(
        text.contains(lyracore_shared::item::ItemRefusal::NotInCombat.as_tag()),
        "{text}"
    );
    assert!(mount_auras(&shard).is_empty());

    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET unit_flags = {flags}, combat_until_ms = 0 WHERE guid = 1"
    ));
    use_reins(&shard);
    assert_eq!(mount_auras(&shard).len(), 2);
}

fn rider_flags(shard: &Standalone) -> u32 {
    let rows = shard.query_rows("SELECT unit_flags FROM game_world_entity WHERE guid = 1");
    number::<u32>(&rows[0], "unit_flags")
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn reusable_reins_restore_the_mount_on_rebuild_and_clear_it_on_dismount() {
    let shard = fixture("mount-lifetime");
    train_riding(&shard);
    let items = reins(&shard);

    use_reins(&shard);
    assert_eq!(mount_auras(&shard).len(), 2);
    assert_projection(&shard, 1147, 16_000);
    assert_eq!(reins(&shard), items);

    shard.assert_sql("DELETE FROM game_world_entity WHERE guid = 1");
    shard.assert_call("debug_spawn_player_entity", &[RIDER]);
    assert_eq!(mount_auras(&shard).len(), 2);
    assert_projection(&shard, 1147, 16_000);

    bind_session(&shard);
    for entry in ["gw_player_world_port", "gw_player_login"] {
        shard.assert_call(entry, &[RIDER, &actor(RIDER)]);
        assert_eq!(mount_auras(&shard).len(), 2);
        assert_projection(&shard, 1147, 16_000);
        assert_eq!(reins(&shard), items);
    }

    shard.assert_call("gw_cancel_aura", &[&actor(RIDER), MOUNT]);
    assert!(mount_auras(&shard).is_empty());
    assert_projection(&shard, 0, 10_000);

    use_reins(&shard);
    assert_projection(&shard, 1147, 16_000);
    let wolf = spawn_wolf_at_feet(&shard);
    let auras = mount_auras(&shard);
    let refused = shard.call("gw_attack", &[&actor(RIDER), &wolf]);
    assert!(!refused.status.success());
    assert_eq!(mount_auras(&shard), auras);
    assert_projection(&shard, 1147, 16_000);
    assert!(shard
        .query_rows("SELECT target_guid FROM game_melee_attack WHERE attacker_guid = 1")
        .is_empty());
    shard.assert_call("gw_cancel_aura", &[&actor(RIDER), MOUNT]);
    shard.assert_call("gw_attack", &[&actor(RIDER), &wolf]);
    assert_eq!(reins(&shard), items);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn world_entry_preserves_godmode_and_the_unmounted_speed_multiplier() {
    let shard = fixture("gm-world-entry");
    bind_session(&shard);
    shard.assert_sql(
        "UPDATE game_world_entity SET godmode = true, run_speed_mult_bp = 15000 WHERE guid = 1",
    );
    for entry in ["gw_player_world_port", "gw_player_login"] {
        shard.assert_call(entry, &[RIDER, &actor(RIDER)]);
        assert_projection(&shard, 0, 15_000);
        let live = shard.query_rows("SELECT godmode FROM game_world_entity WHERE guid = 1");
        assert_eq!(live[0]["godmode"], "true");
        let durable = shard.query_rows(
            "SELECT pending_godmode, pending_run_speed_mult_bp FROM game_character WHERE guid = 1",
        );
        assert_eq!(durable[0]["pending_godmode"], "true");
        assert_eq!(durable[0]["pending_run_speed_mult_bp"], "15000");
    }
}

// vmangos item 16338 asks for the old Horse Riding line 148, not Riding 762.
#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_mount_item_naming_an_old_riding_line_ignores_the_riding_skill() {
    let shard = fixture("mount-racial-line");
    train_riding(&shard);
    require_on_reins(&shard, 148, 1);
    let items = reins(&shard);

    let refused = shard.call("gw_use_item", &[&actor(RIDER), &items[0]["slot"]]);
    assert!(
        String::from_utf8_lossy(&refused.stderr)
            .contains(lyracore_shared::item::ItemRefusal::NoProficiency.as_tag()),
        "{refused:?}"
    );
    assert!(mount_auras(&shard).is_empty());

    shard.assert_call("debug_set_skill", &[RIDER, "148", "1"]);
    use_reins(&shard);
    assert_eq!(mount_auras(&shard).len(), 2);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_dungeon_refuses_a_mount_and_dismounts_an_arriving_rider_but_zul_farrak_does_neither() {
    const ZUL_FARRAK: u32 = 209;
    const DEADMINES: u32 = 36;
    let shard = fixture("mount-dungeon");
    shard.clear_schedule("game_creature_move_schedule");
    for map_id in [ZUL_FARRAK, DEADMINES] {
        shard.insert_row(
            "game_map",
            &[
                ("id", &map_id),
                ("internal_name", &"Fixture"),
                ("name", &"Fixture"),
                ("map_type", &1),
            ],
        );
    }
    let enter = |map_id: u32| {
        shard.assert_call(
            "debug_teleport",
            &[RIDER, &map_id.to_string(), "0.0", "0.0", "0.0", "0.0"],
        );
    };
    train_riding(&shard);
    use_reins(&shard);

    enter(ZUL_FARRAK);
    assert_eq!(mount_auras(&shard).len(), 2);
    enter(DEADMINES);
    assert!(mount_auras(&shard).is_empty());
    assert_projection(&shard, 0, 10_000);

    shard.assert_call("debug_learn_spell", &[RIDER, MOUNT]);
    assert!(
        poll_until(POLL_TIMEOUT, || {
            let refused = shard.call("debug_cast_spell", &[RIDER, MOUNT, "0"]);
            !refused.status.success()
                && String::from_utf8_lossy(&refused.stderr).contains("you cannot mount here")
        }),
        "a dungeon map must refuse the mount cast"
    );
    let items = reins(&shard);
    assert!(
        poll_until(POLL_TIMEOUT, || {
            let refused = shard.call("gw_use_item", &[&actor(RIDER), &items[0]["slot"]]);
            !refused.status.success()
                && String::from_utf8_lossy(&refused.stderr).contains("item:cast_refused")
        }),
        "a mount item must carry the cast's own reason to the client"
    );
    assert!(mount_auras(&shard).is_empty());

    enter(ZUL_FARRAK);
    use_reins(&shard);
    assert_eq!(mount_auras(&shard).len(), 2);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn booty_bay_dismounts_an_arriving_rider_and_refuses_the_mount() {
    const BOOTY_BAY: u32 = 35;
    const SPOT: f32 = 500.0;
    let shard = fixture("mount-booty-bay");
    shard.clear_schedule("game_creature_move_schedule");
    let cell = lyracore_shared::terrain::cell_index(SPOT).unwrap();
    support::put_terrain_cells(
        &shard,
        0,
        &[support::flat_terrain_cell(cell, cell, 0.0, BOOTY_BAY)],
    );
    train_riding(&shard);
    use_reins(&shard);
    assert_eq!(mount_auras(&shard).len(), 2);

    let spot = SPOT.to_string();
    shard.assert_call("debug_teleport", &[RIDER, "0", &spot, &spot, "0.0", "0.0"]);
    assert!(mount_auras(&shard).is_empty());
    assert_projection(&shard, 0, 10_000);

    shard.assert_call("debug_learn_spell", &[RIDER, MOUNT]);
    assert!(
        poll_until(POLL_TIMEOUT, || {
            let refused = shard.call("debug_cast_spell", &[RIDER, MOUNT, "0"]);
            !refused.status.success()
                && String::from_utf8_lossy(&refused.stderr).contains("you cannot mount here")
        }),
        "Booty Bay must refuse the mount cast"
    );
    assert!(mount_auras(&shard).is_empty());

    // A quest's start spell reaches cast_triggered outside the ordinary mount cast gate.
    const QUEST: u32 = 5_143_900;
    let giver_entry = lyracore_package_delta::fixture_ids::SCENARIO_QUESTGIVER_ENTRY;
    shard.assert_call(
        "debug_spawn_at_feet",
        &[RIDER, &giver_entry.to_string(), "2"],
    );
    let giver = shard
        .query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE entry = {giver_entry}"
        ))
        .into_iter()
        .map(|row| number::<u64>(&row, "guid"))
        .max()
        .unwrap();
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET npc_flags = 2, faction_template = 35 WHERE guid = {giver}"
    ));
    shard.insert_row(
        "game_quest_template",
        &[
            ("entry", &QUEST),
            ("min_level", &1),
            ("quest_level", &1),
            ("title", &"Riding lesson"),
        ],
    );
    shard.insert_row(
        "game_creature_quest",
        &[
            ("id", &QUEST),
            ("creature_entry", &giver_entry),
            ("quest_entry", &QUEST),
            ("role", &0),
        ],
    );
    shard.insert_row(
        "game_quest_acceptance",
        &[
            ("quest_entry", &QUEST),
            ("start_spell", &FIXTURE_MOUNT_SPELL),
        ],
    );
    shard.assert_call(
        "debug_accept_quest",
        &[RIDER, &giver.to_string(), &QUEST.to_string()],
    );
    assert!(
        mount_auras(&shard).is_empty(),
        "a triggered mount also obeys the area restriction"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn reins_resolve_the_mount_creature_to_its_model_on_cast_and_rebuild() {
    use lyracore_shared::spell::taxonomy::{A_MOUNTED, P_ENTRY};
    let shard = fixture("mount-model");
    train_riding(&shard);
    shard.assert_sql(&format!(
        "UPDATE game_creature_template SET display_id = 2404 WHERE entry = {TEST_WOLF_ENTRY}"
    ));
    shard.assert_sql(&format!("UPDATE game_spell_effect SET p_0 = {TEST_WOLF_ENTRY}, p_0_kind = {P_ENTRY} WHERE spell_id = {FIXTURE_MOUNT_SPELL} AND kind = {A_MOUNTED}"));
    use_reins(&shard);
    assert_projection(&shard, 2404, 16_000);
    shard.assert_sql("DELETE FROM game_world_entity WHERE guid = 1");
    shard.assert_call("debug_spawn_player_entity", &[RIDER]);
    assert_projection(&shard, 2404, 16_000);
}
