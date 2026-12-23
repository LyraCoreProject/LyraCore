mod support;

use lyracore_package_delta::fixture_ids::{
    FIXTURE_MOUNT_SPELL, LEARN_APPRENTICE_RIDING_SPELL_ID, RIDING_TRAINER_ENTRY, TEST_WOLF_ENTRY,
};
use lyracore_package_delta::packed_spell_effect_id;
use lyracore_shared::guid;
use lyracore_shared::spell::taxonomy::{
    A_CONTROL, A_FLAG, A_INERT, A_PERIODIC_TRIGGER, A_STEALTH, CAST_FLAG_AIMS_AT_ENEMIES,
    CAST_FLAG_ALWAYS_HIT, CAST_FLAG_CHANNELED, CAST_FLAG_STEALTH_SAFE, E_DAMAGE, E_HEAL, E_TRIGGER,
    M_STUN, P_MECHANIC, T_SELF, T_TARGET_ANY, T_TARGET_ENEMY,
};
use support::{
    actor, event_rows, fence_subscription, number, subscribe_with_fence, Standalone,
    TableSubscription,
};

const PLAYER: &str = "1";
const WOLF_GUID: u64 = guid::creature(TEST_WOLF_ENTRY, 1);
const PARENT: u32 = 5_098_401;
const CHILD: u32 = 5_098_402;
const STEALTH: u32 = 5_098_403;
const DEATH_RULE_ID: u64 = 5_098_404;
const ENLARGER: u32 = 5_098_405;
const TRIGGER_DEPTH_LIMIT: usize = 8;
const NESTED_RESOLUTION_BUDGET: usize = 1024;

const VANISH: u32 = 1856;
const VANISH_PURGE: u32 = 18461;

fn stage_vanish(name: &str) -> Standalone {
    use lyracore_shared::spell::taxonomy::SPELL_FAMILY_ROGUE;

    let shard = stage(name);
    spell(&shard, VANISH, &[("cast_flags", &CAST_FLAG_STEALTH_SAFE)]);
    for (index, child) in [(0, CHILD), (1, VANISH_PURGE)] {
        effect(
            &shard,
            VANISH,
            index,
            &[
                ("kind", &E_TRIGGER),
                ("target", &T_SELF),
                ("trigger_spell", &child),
            ],
        );
        spell(&shard, child, &[("duration_ms", &10_000u32)]);
        effect(&shard, child, 0, &[("kind", &A_INERT), ("target", &T_SELF)]);
    }
    const ACTION_CANCELS: u16 = 0x100;
    for rank in [STEALTH, STEALTH + 1] {
        spell(
            &shard,
            rank,
            &[
                ("family_name", &SPELL_FAMILY_ROGUE),
                ("family_flags", &0x0040_0000u64),
                ("dispel_type", &5u8),
                ("aura_interrupt", &ACTION_CANCELS),
                ("duration_ms", &600_000u32),
            ],
        );
        effect(
            &shard,
            rank,
            0,
            &[("kind", &A_STEALTH), ("target", &T_SELF)],
        );
    }
    shard.insert_row(
        "game_spell_book_successor",
        &[
            ("spell_id", &STEALTH),
            ("successor_spell_id", &(STEALTH + 1)),
        ],
    );
    for id in [VANISH, STEALTH, STEALTH + 1] {
        shard.assert_call("debug_learn_spell", &[PLAYER, &id.to_string()]);
    }
    shard
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn vanish_replaces_only_the_purge_trigger_and_casts_the_visible_stealth_rank() {
    use lyracore_shared::spell::taxonomy::{A_MOD_SPEED, M_ROOT, P_SPEED_KIND, SPEED_MOVE};

    let shard = stage_vanish("vanish-stealth");
    // Put the active rank on cooldown, then make the next cast start no new timer.
    let rank = STEALTH + 1;
    shard.assert_sql(&format!(
        "UPDATE game_spell SET cooldown_ms = 60000 WHERE spell_id = {rank}"
    ));
    shard.assert_call("debug_force_cast", &[PLAYER, &rank.to_string()]);
    shard.assert_sql(&format!(
        "UPDATE game_spell SET cooldown_ms = 0 WHERE spell_id = {rank}"
    ));
    assert_eq!(cooldowns(&shard, PLAYER, rank), 1);
    assert_eq!(
        auras(&shard, rank),
        1,
        "Stealth lands before the first action"
    );
    for (id, kind, source, param, value) in [
        (1130u32, A_FLAG, 68, 0, 0),
        (PARENT, A_MOD_SPEED, 33, P_SPEED_KIND, i32::from(SPEED_MOVE)),
        (4285, A_MOD_SPEED, 0, P_SPEED_KIND, i32::from(SPEED_MOVE)),
        (ENLARGER, A_CONTROL, 26, P_MECHANIC, M_ROOT),
    ] {
        spell(&shard, id, &[("duration_ms", &60_000u32)]);
        effect(
            &shard,
            id,
            0,
            &[
                ("kind", &kind),
                ("target", &T_SELF),
                ("p_1", &source),
                ("p_0_kind", &param),
                ("p_0", &value),
                ("base_points", &-20),
            ],
        );
        if id == 1130 {
            effect(&shard, id, 1, &[("kind", &A_INERT), ("target", &T_SELF)]);
        }
        shard.assert_call("debug_force_cast", &[PLAYER, &id.to_string()]);
    }
    assert_eq!(auras(&shard, rank), 0);
    assert_eq!(auras(&shard, 1130), 2);
    for id in [PARENT, 4285, ENLARGER] {
        assert_eq!(auras(&shard, id), 1);
    }
    shard.assert_call("debug_cast_spell", &[PLAYER, &VANISH.to_string(), PLAYER]);
    assert_eq!(cooldowns(&shard, PLAYER, rank), 0);
    for id in [1130, PARENT, ENLARGER, VANISH_PURGE, STEALTH] {
        assert_eq!(auras(&shard, id), 0, "spell {id}");
    }
    for id in [4285, CHILD, STEALTH + 1] {
        assert_eq!(auras(&shard, id), 1, "spell {id}");
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn vanish_purges_tracking_even_when_dispel_immunity_prevents_stealth() {
    let shard = stage_vanish("vanish-immunity");
    for (id, source) in [(PARENT, 41), (1130, 68)] {
        spell(
            &shard,
            id,
            &[("duration_ms", &60_000u32), ("attributes_ex", &0x10000u32)],
        );
        effect(
            &shard,
            id,
            0,
            &[
                ("kind", &A_FLAG),
                ("target", &T_SELF),
                ("p_1", &source),
                ("p_0", &5),
            ],
        );
        shard.assert_call("debug_force_cast", &[PLAYER, &id.to_string()]);
    }
    assert_eq!(auras(&shard, 1130), 1);
    shard.assert_call("debug_cast_spell", &[PLAYER, &VANISH.to_string(), PLAYER]);
    assert_eq!(auras(&shard, 1130), 0);
    assert_eq!(auras(&shard, PARENT), 1);
    assert_eq!(auras(&shard, STEALTH + 1), 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_trigger_child_cast_on_cooldown_still_applies() {
    let shard = stage("trigger-child-cooldown");
    spell(&shard, PARENT, &[]);
    spell(&shard, CHILD, &[("cooldown_ms", &60_000u32)]);
    trigger_effect(&shard, 0, T_SELF);
    heal_child(&shard);
    learn_parent(&shard);

    cast_parent(&shard, PLAYER);
    let healed_once = health(&shard);
    assert!(healed_once > 5000, "the first trigger child heals");
    assert_eq!(cooldowns(&shard, "1", CHILD), 1);

    cast_parent(&shard, PLAYER);
    assert!(health(&shard) > healed_once, "the child on cooldown heals");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_dead_creatures_trigger_child_cast_resolves() {
    let shard = stage("trigger-child-dead-caster");
    shard.clear_schedule("game_melee_schedule");
    spell(&shard, PARENT, &[]);
    spell(&shard, CHILD, &[("cooldown_ms", &60_000u32)]);
    trigger_effect(&shard, 0, T_SELF);
    let rules = format!(
        "{DEATH_RULE_ID},death:always,100,4294967295,once,all,ordinary,any-posture,\
         cast:{PARENT}:self:0:1:0:0:0"
    );
    shard.assert_call(
        "debug_stage_eventai_revision_fixture",
        &[
            &WOLF_GUID.to_string(),
            PLAYER,
            &lyracore_shared::eventai::encode_definition(
                &format!("entry:{TEST_WOLF_ENTRY}"),
                &rules,
            ),
        ],
    );

    shard.assert_call("debug_kill_creature", &[PLAYER, &WOLF_GUID.to_string()]);
    assert_eq!(
        cooldowns(&shard, &WOLF_GUID.to_string(), CHILD),
        1,
        "the child of the wolf's death cast resolves and starts its cooldown"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_trigger_child_cast_out_of_its_range_still_applies() {
    let shard = stage("trigger-child-range");
    spell(&shard, PARENT, &[("range_yd", &40u32)]);
    spell(&shard, CHILD, &[("range_yd", &5u32)]);
    trigger_effect(&shard, 0, T_TARGET_ANY);
    heal_child(&shard);
    learn_parent(&shard);
    let wolf = nearby_wolf(&shard, "30");

    cast_parent(&shard, &wolf);
    assert!(health(&shard) > 5000, "the child heals its caster");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_trigger_child_cast_applies_after_its_parent_spends_all_power() {
    let shard = stage("trigger-child-power");
    let power_type = number::<u32>(
        &shard.query_rows("SELECT unit_bytes_0 FROM game_world_entity WHERE guid = 1")[0],
        "unit_bytes_0",
    ) >> 24;
    spell(
        &shard,
        PARENT,
        &[("power_type", &power_type), ("cost", &100u32)],
    );
    spell(
        &shard,
        CHILD,
        &[("power_type", &power_type), ("cost", &50u32)],
    );
    trigger_effect(&shard, 0, T_SELF);
    heal_child(&shard);
    learn_parent(&shard);
    shard.assert_call("debug_set_power", &[PLAYER, "100"]);

    cast_parent(&shard, PLAYER);
    assert!(health(&shard) > 5000, "the child heals without power");
    assert_eq!(power(&shard), 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_trigger_child_cast_applies_after_its_parent_stuns_the_caster() {
    let shard = stage("trigger-child-stunned");
    spell(&shard, PARENT, &[("duration_ms", &60_000u32)]);
    spell(&shard, CHILD, &[]);
    effect(
        &shard,
        PARENT,
        0,
        &[
            ("kind", &A_CONTROL),
            ("target", &T_SELF),
            ("p_0", &M_STUN),
            ("p_0_kind", &P_MECHANIC),
        ],
    );
    trigger_effect(&shard, 1, T_SELF);
    heal_child(&shard);
    learn_parent(&shard);

    cast_parent(&shard, PLAYER);
    assert_eq!(auras(&shard, PARENT), 1, "the parent stuns its caster");
    assert!(health(&shard) > 5000, "the stunned caster's child heals");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_mount_spells_trigger_child_cast_leaves_its_caster_mounted() {
    let shard = stage("trigger-child-mount");
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    shard.assert_call("debug_set_level", &[PLAYER, "20"]);
    shard.assert_call("debug_set_money", &[PLAYER, "1000"]);
    train_riding(&shard);
    shard.assert_sql(
        "UPDATE game_world_entity SET health = 5000, max_health = 10000 WHERE guid = 1",
    );
    spell(&shard, CHILD, &[]);
    heal_child(&shard);
    effect(
        &shard,
        FIXTURE_MOUNT_SPELL,
        2,
        &[
            ("kind", &E_TRIGGER),
            ("target", &T_SELF),
            ("trigger_spell", &CHILD),
        ],
    );
    shard.assert_call(
        "debug_learn_spell",
        &[PLAYER, &FIXTURE_MOUNT_SPELL.to_string()],
    );

    shard.assert_call(
        "debug_cast_spell",
        &[PLAYER, &FIXTURE_MOUNT_SPELL.to_string(), "0"],
    );
    assert!(health(&shard) > 5000, "the mount's child heals");
    assert_eq!(
        auras(&shard, FIXTURE_MOUNT_SPELL),
        2,
        "the rider stays mounted"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_mounted_unit_refuses_even_a_triggered_aura_that_mounting_cancels() {
    let shard = stage("trigger-child-mount-cancel");
    spell(&shard, PARENT, &[]);
    trigger_effect(&shard, 0, T_SELF);
    spell(
        &shard,
        CHILD,
        &[("duration_ms", &600_000u32), ("aura_interrupt", &8u16)],
    );
    effect(&shard, CHILD, 0, &[("kind", &A_INERT), ("target", &T_SELF)]);
    shard.assert_sql("UPDATE game_world_entity SET mount_display_id = 1147 WHERE guid = 1");
    let child = CHILD.to_string();
    assert!(!shard
        .call("debug_force_cast", &[PLAYER, &child])
        .status
        .success());
    shard.assert_call("debug_force_cast", &[PLAYER, &PARENT.to_string()]);
    assert_eq!(auras(&shard, CHILD), 0);

    shard.assert_sql("UPDATE game_world_entity SET mount_display_id = 0 WHERE guid = 1");
    shard.assert_call("debug_force_cast", &[PLAYER, &PARENT.to_string()]);
    assert_eq!(auras(&shard, CHILD), 1);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_player_only_spell_refuses_a_creature_before_triggering_its_child() {
    let shard = stage("trigger-child-player-only");
    let wolf = nearby_wolf(&shard, "5");
    spell(
        &shard,
        PARENT,
        &[("range_yd", &40u32), ("attributes_ex_3", &0x100u32)],
    );
    trigger_effect(&shard, 0, T_TARGET_ANY);
    spell(&shard, CHILD, &[]);
    heal_child(&shard);
    let parent = PARENT.to_string();
    assert!(!shard
        .call("debug_force_cast_at", &[PLAYER, &parent, &wolf])
        .status
        .success());
    assert_eq!(health(&shard), 5000);
    shard.assert_call("debug_force_cast_at", &[PLAYER, &parent, PLAYER]);
    assert!(health(&shard) > 5000);
    shard.assert_sql(&format!(
        "UPDATE game_spell SET attributes_ex_3 = 0 WHERE spell_id = {PARENT}"
    ));
    shard.assert_call("debug_force_cast_at", &[PLAYER, &parent, &wolf]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_stealth_safe_spells_trigger_child_cast_leaves_its_caster_stealthed() {
    let shard = stage("trigger-child-stealth");
    spell(&shard, STEALTH, &[("duration_ms", &600_000u32)]);
    effect(
        &shard,
        STEALTH,
        0,
        &[("kind", &A_STEALTH), ("target", &T_SELF)],
    );
    spell(&shard, PARENT, &[("cast_flags", &CAST_FLAG_STEALTH_SAFE)]);
    spell(&shard, CHILD, &[]);
    trigger_effect(&shard, 0, T_SELF);
    heal_child(&shard);
    learn_parent(&shard);
    shard.assert_call("debug_force_cast", &[PLAYER, &STEALTH.to_string()]);
    assert_eq!(auras(&shard, STEALTH), 1);

    cast_parent(&shard, PLAYER);
    assert!(health(&shard) > 5000, "the child heals");
    assert_eq!(auras(&shard, STEALTH), 1, "the caster stays stealthed");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_cast_ends_the_casters_auras_that_an_action_cancels_unless_it_is_stealth_safe() {
    // `game_spell.aura_interrupt` bit 8 (ACTION_CANCELS), Spell.dbc dispel type 5 (stealth) and
    // aura 16 (MOD_STEALTH), as Prowl carries them.
    const ACTION_CANCELS: u16 = 0x100;
    const DISPEL_STEALTH: u8 = 5;
    const AURA_MOD_STEALTH: i32 = 16;
    let shard = stage("cast-action-cancels");
    spell(
        &shard,
        STEALTH,
        &[
            ("duration_ms", &600_000u32),
            ("aura_interrupt", &ACTION_CANCELS),
            ("dispel_type", &DISPEL_STEALTH),
        ],
    );
    effect(
        &shard,
        STEALTH,
        0,
        &[
            ("kind", &A_FLAG),
            ("target", &T_SELF),
            ("p_1", &AURA_MOD_STEALTH),
        ],
    );
    spell(&shard, PARENT, &[("cast_flags", &CAST_FLAG_STEALTH_SAFE)]);
    spell(&shard, CHILD, &[]);
    trigger_effect(&shard, 0, T_SELF);
    heal_child(&shard);
    learn_parent(&shard);
    shard.assert_call("debug_force_cast", &[PLAYER, &STEALTH.to_string()]);
    shard.assert_call("debug_advance_virtual_clock", &["50000"]);

    cast_parent(&shard, PLAYER);
    assert_eq!(auras(&shard, STEALTH), 1, "a stealth-safe cast spares it");

    shard.assert_sql(&format!(
        "UPDATE game_spell SET cast_flags = 0 WHERE spell_id = {PARENT}"
    ));
    cast_parent(&shard, PLAYER);
    assert_eq!(
        auras(&shard, STEALTH),
        0,
        "vmangos Spell::prepare ends it at a cast that is not triggered"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_completed_cast_aimed_at_enemies_ends_the_casters_auras_that_attacking_cancels() {
    // `game_spell.aura_interrupt` bit 10 (ATTACKING_CANCELS 0x1000), as World Enlarger carries it.
    const ATTACKING_CANCELS: u16 = 0x400;
    let shard = stage("cast-attacking-cancels");
    spell(
        &shard,
        ENLARGER,
        &[
            ("duration_ms", &600_000u32),
            ("aura_interrupt", &ATTACKING_CANCELS),
        ],
    );
    effect(
        &shard,
        ENLARGER,
        0,
        &[("kind", &A_INERT), ("target", &T_SELF)],
    );
    spell(&shard, PARENT, &[]);
    spell(&shard, CHILD, &[]);
    trigger_effect(&shard, 0, T_SELF);
    heal_child(&shard);
    learn_parent(&shard);
    shard.assert_call("debug_force_cast", &[PLAYER, &ENLARGER.to_string()]);
    shard.assert_call("debug_advance_virtual_clock", &["50000"]);

    cast_parent(&shard, PLAYER);
    assert_eq!(auras(&shard, ENLARGER), 1, "a helpful cast keeps it");

    shard.assert_sql(&format!(
        "UPDATE game_spell SET cast_flags = {CAST_FLAG_AIMS_AT_ENEMIES} WHERE spell_id = {PARENT}"
    ));
    cast_parent(&shard, PLAYER);
    assert_eq!(
        auras(&shard, ENLARGER),
        0,
        "vmangos Spell::cast ends it when a spell aimed at enemies completes"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_trigger_child_casts_damage_breaks_its_casters_stealth_whatever_its_target_detects() {
    let shard = stage("trigger-child-damage-stealth");
    stealth_safe_parent(&shard, &[]);
    trigger_effect(&shard, 0, T_TARGET_ANY);
    damage_child(&shard);
    let wolf = stealthed_beside_wolf(&shard, "20");

    cast_parent(&shard, &wolf);
    assert!(wolf_damaged(&shard, &wolf), "the child hits the wolf");
    assert_eq!(
        auras(&shard, STEALTH),
        0,
        "the damage breaks stealth though the wolf 20 yards away cannot detect the caster"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_periodic_trigger_casts_damage_breaks_its_casters_stealth() {
    let shard = stage("periodic-trigger-damage-stealth");
    shard.clear_schedule("game_melee_schedule");
    stealth_safe_parent(&shard, &[("duration_ms", &10_000u32)]);
    effect(
        &shard,
        PARENT,
        0,
        &[
            ("kind", &A_PERIODIC_TRIGGER),
            ("target", &T_TARGET_ANY),
            ("period_ms", &1_000u32),
            ("trigger_spell", &CHILD),
        ],
    );
    damage_child(&shard);
    let wolf = stealthed_beside_wolf(&shard, "20");

    cast_parent(&shard, &wolf);
    assert_eq!(
        auras(&shard, STEALTH),
        1,
        "the parent leaves its caster stealthed"
    );
    shard.assert_call("debug_advance_roll_batch", &["40"]);
    assert!(
        wolf_damaged(&shard, &wolf),
        "a periodic trigger hits the wolf"
    );
    assert_eq!(
        auras(&shard, STEALTH),
        0,
        "the triggered damage breaks stealth"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_channel_delivers_the_trigger_that_falls_due_at_its_end_between_aura_passes() {
    let shard = stage("channel-last-trigger");
    // The Aura pass runs every second; a 2.5 s channel ticking every 1.25 s ends between passes.
    spell(
        &shard,
        PARENT,
        &[
            ("duration_ms", &2_500u32),
            ("cast_flags", &CAST_FLAG_CHANNELED),
        ],
    );
    effect(
        &shard,
        PARENT,
        0,
        &[
            ("kind", &A_PERIODIC_TRIGGER),
            ("target", &T_SELF),
            ("period_ms", &1_250u32),
            ("trigger_spell", &CHILD),
        ],
    );
    spell(
        &shard,
        CHILD,
        &[("duration_ms", &60_000u32), ("max_stacks", &10u8)],
    );
    effect(&shard, CHILD, 0, &[("kind", &A_INERT), ("target", &T_SELF)]);
    learn_parent(&shard);
    let stacks = |shard: &Standalone| -> u32 {
        shard
            .query_rows(&format!(
                "SELECT stacks FROM game_aura WHERE target_guid = 1 AND spell_id = {CHILD}"
            ))
            .first()
            .map_or(0, |row| number(row, "stacks"))
    };

    cast_parent(&shard, PLAYER);
    // 2.3 s holds the first trigger at 1.25 s, not the second at the channel's end.
    shard.assert_call("debug_advance_roll_batch", &["46"]);
    assert_eq!(stacks(&shard), 1, "the first trigger lands");
    shard.assert_call("debug_advance_roll_batch", &["60"]);
    assert_eq!(auras(&shard, PARENT), 0, "the channel has ended");
    assert_eq!(
        stacks(&shard),
        2,
        "vmangos Aura::Update delivers the tick due at the channel's last instant"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_harmful_trigger_child_cast_without_damage_leaves_its_caster_stealthed() {
    let shard = stage("trigger-child-stun-stealth");
    stealth_safe_parent(&shard, &[]);
    trigger_effect(&shard, 0, T_TARGET_ANY);
    spell(
        &shard,
        CHILD,
        &[("duration_ms", &10_000u32), ("is_negative", &true)],
    );
    effect(
        &shard,
        CHILD,
        0,
        &[
            ("kind", &A_CONTROL),
            ("target", &T_TARGET_ENEMY),
            ("p_0", &M_STUN),
            ("p_0_kind", &P_MECHANIC),
        ],
    );
    let wolf = stealthed_beside_wolf(&shard, "3");

    cast_parent(&shard, &wolf);
    let stuns = shard.query_rows(&format!(
        "SELECT id FROM game_aura WHERE target_guid = {wolf} AND spell_id = {CHILD}"
    ));
    assert_eq!(stuns.len(), 1, "the child stuns the wolf");
    assert_eq!(auras(&shard, STEALTH), 1, "the caster stays stealthed");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn two_spells_that_trigger_each_other_resolve_to_the_trigger_depth_and_stop() {
    let shard = stage("trigger-child-loop");
    shard.clear_schedule("game_event_reaper_schedule");
    spell(&shard, PARENT, &[]);
    spell(&shard, CHILD, &[]);
    trigger_effect(&shard, 0, T_SELF);
    effect(
        &shard,
        CHILD,
        0,
        &[
            ("kind", &E_TRIGGER),
            ("target", &T_SELF),
            ("trigger_spell", &PARENT),
        ],
    );
    learn_parent(&shard);
    let events = subscribe_with_fence(&shard, &["SELECT * FROM game_spell_cast_event_live"]);

    cast_parent(&shard, PLAYER);
    fence_subscription(&shard, &events);
    assert_eq!(
        (gos(&events, PARENT), gos(&events, CHILD)),
        (TRIGGER_DEPTH_LIMIT / 2, TRIGGER_DEPTH_LIMIT / 2),
        "the first eight links resolve and the ninth is refused"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn two_spells_that_each_trigger_the_other_three_times_stop_at_the_nested_resolution_budget() {
    let shard = stage("trigger-child-fan-out");
    shard.clear_schedule("game_event_reaper_schedule");
    spell(&shard, PARENT, &[]);
    spell(&shard, CHILD, &[]);
    for index in 0..3 {
        trigger_effect(&shard, index, T_SELF);
        effect(
            &shard,
            CHILD,
            index,
            &[
                ("kind", &E_TRIGGER),
                ("target", &T_SELF),
                ("trigger_spell", &PARENT),
            ],
        );
    }
    learn_parent(&shard);
    let events = subscribe_with_fence(&shard, &["SELECT * FROM game_spell_cast_event_live"]);

    cast_parent(&shard, PLAYER);
    fence_subscription(&shard, &events);
    assert_eq!(
        gos(&events, PARENT) + gos(&events, CHILD),
        1 + NESTED_RESOLUTION_BUDGET,
        "1024 nested links resolve, not the 3279 that fan-out three makes in eight links"
    );
}

fn gos(events: &TableSubscription, spell_id: u32) -> usize {
    event_rows(events, "game_spell_cast_event_live")
        .iter()
        .filter(|row| row["spell_id"] == spell_id.to_string() && row["kind"] == "2")
        .count()
}

fn stealth_safe_parent(shard: &Standalone, extra: &[(&str, &dyn std::fmt::Display)]) {
    let mut fields: Vec<(&str, &dyn std::fmt::Display)> = vec![
        ("cast_flags", &CAST_FLAG_STEALTH_SAFE),
        ("range_yd", &40u32),
    ];
    fields.extend_from_slice(extra);
    spell(shard, PARENT, &fields);
    learn_parent(shard);
}

fn damage_child(shard: &Standalone) {
    spell(
        shard,
        CHILD,
        &[
            ("cast_flags", &CAST_FLAG_ALWAYS_HIT),
            ("is_negative", &true),
            ("school_mask", &1u8),
        ],
    );
    effect(
        shard,
        CHILD,
        0,
        &[
            ("kind", &E_DAMAGE),
            ("base_points", &10),
            ("target", &T_TARGET_ENEMY),
        ],
    );
}

// Returns the guid of a wolf spawned `distance_yd` in front of the stealthed caster.
fn stealthed_beside_wolf(shard: &Standalone, distance_yd: &str) -> String {
    spell(shard, STEALTH, &[("duration_ms", &600_000u32)]);
    effect(
        shard,
        STEALTH,
        0,
        &[("kind", &A_STEALTH), ("target", &T_SELF)],
    );
    let wolf = nearby_wolf(shard, distance_yd);
    shard.assert_call("debug_force_cast", &[PLAYER, &STEALTH.to_string()]);
    assert_eq!(auras(shard, STEALTH), 1);
    wolf
}

fn nearby_wolf(shard: &Standalone, distance_yd: &str) -> String {
    shard.assert_call(
        "debug_spawn_at_feet",
        &[PLAYER, &TEST_WOLF_ENTRY.to_string(), distance_yd],
    );
    let wolf = shard
        .query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY} \
             AND guid != {WOLF_GUID}"
        ))
        .pop()
        .expect("the spawned wolf must exist")["guid"]
        .clone();
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET simulation_indexed = false WHERE guid = {wolf}"
    ));
    wolf
}

fn wolf_damaged(shard: &Standalone, wolf: &str) -> bool {
    let row = &shard.query_rows(&format!(
        "SELECT health, max_health FROM game_world_entity WHERE guid = {wolf}"
    ))[0];
    number::<u32>(row, "health") < number::<u32>(row, "max_health")
}

fn stage(name: &str) -> Standalone {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.clear_schedule("game_creature_move_schedule");
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_spawn_player_entity", &[PLAYER]);
    shard.assert_sql(
        "UPDATE game_world_entity SET health = 5000, max_health = 10000 WHERE guid = 1",
    );
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    shard
}

fn spell(shard: &Standalone, spell_id: u32, extra: &[(&str, &dyn std::fmt::Display)]) {
    let name = format!("Trigger child fixture {spell_id}");
    let mut fields: Vec<(&str, &dyn std::fmt::Display)> = vec![
        ("spell_id", &spell_id),
        ("name", &name),
        ("gcd_ms", &0u32),
        ("spell_level", &1u32),
    ];
    fields.extend_from_slice(extra);
    shard.insert_row("game_spell", &fields);
}

fn effect(shard: &Standalone, spell_id: u32, index: u8, extra: &[(&str, &dyn std::fmt::Display)]) {
    let id = packed_spell_effect_id(spell_id, index);
    let mut fields: Vec<(&str, &dyn std::fmt::Display)> = vec![
        ("id", &id),
        ("spell_id", &spell_id),
        ("effect_index", &index),
    ];
    fields.extend_from_slice(extra);
    shard.insert_row("game_spell_effect", &fields);
}

fn trigger_effect(shard: &Standalone, index: u8, target: u8) {
    effect(
        shard,
        PARENT,
        index,
        &[
            ("kind", &E_TRIGGER),
            ("target", &target),
            ("trigger_spell", &CHILD),
        ],
    );
}

fn heal_child(shard: &Standalone) {
    effect(
        shard,
        CHILD,
        0,
        &[
            ("kind", &E_HEAL),
            ("base_points", &100),
            ("target", &T_SELF),
        ],
    );
}

fn learn_parent(shard: &Standalone) {
    shard.assert_call("debug_learn_spell", &[PLAYER, &PARENT.to_string()]);
}

fn cast_parent(shard: &Standalone, target: &str) {
    shard.assert_call("debug_cast_spell", &[PLAYER, &PARENT.to_string(), target]);
}

fn train_riding(shard: &Standalone) {
    shard.assert_call(
        "debug_spawn_at_feet",
        &[PLAYER, &RIDING_TRAINER_ENTRY.to_string(), "5"],
    );
    let trainer = shard.query_rows(&format!(
        "SELECT guid FROM game_world_entity WHERE entry = {RIDING_TRAINER_ENTRY}"
    ))[0]["guid"]
        .clone();
    shard.assert_call(
        "gw_trainer_buy",
        &[
            &actor(PLAYER),
            &trainer,
            &LEARN_APPRENTICE_RIDING_SPELL_ID.to_string(),
        ],
    );
}

fn health(shard: &Standalone) -> u32 {
    number(
        &shard.query_rows("SELECT health FROM game_world_entity WHERE guid = 1")[0],
        "health",
    )
}

fn power(shard: &Standalone) -> u32 {
    number(
        &shard.query_rows("SELECT power FROM game_world_entity WHERE guid = 1")[0],
        "power",
    )
}

fn auras(shard: &Standalone, spell_id: u32) -> usize {
    shard
        .query_rows(&format!(
            "SELECT id FROM game_aura WHERE target_guid = 1 AND spell_id = {spell_id}"
        ))
        .len()
}

fn cooldowns(shard: &Standalone, caster_guid: &str, spell_id: u32) -> usize {
    shard
        .query_rows(&format!(
            "SELECT id FROM game_spell_cd WHERE caster_guid = {caster_guid} \
             AND spell_id = {spell_id}"
        ))
        .len()
}
