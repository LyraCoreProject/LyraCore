mod support;

use lyracore_shared::spell::taxonomy::{E_ENERGIZE, E_SCRIPTED, T_SELF, T_TARGET_ANY};

use std::collections::BTreeMap;

use lyracore_package_delta::fixture_ids::TEST_WOLF_ENTRY;
use lyracore_package_delta::packed_spell_effect_id;
use lyracore_shared::constants::unit_flags;
use support::{event_rows, fence_subscription, subscribe_with_fence, Standalone};

type SqlRow = BTreeMap<String, String>;

const PLAYER: u64 = 1;

const E_HEAL_SCRIPT_SPELL: u32 = 50_900;
const E_NOOP_SCRIPT_ID_ZERO_SPELL: u32 = 50_901;
const E_GATE_SPELL: u32 = 50_902;
const E_PARTIAL_FAILURE_SPELL: u32 = 50_903;

const HEAL_SCRIPT: u32 = 100_900;
const GATE_SCRIPT: u32 = 100_902;
const FAILING_SCRIPT: u32 = 100_903;

const HEAL_SCRIPT_COST: u32 = 30;
const GATE_SPELL_COST: u32 = 40;

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_enabled_scripted_effect_heals_the_resolved_target_and_credits_xp_to_the_caster() {
    let mut standalone = Standalone::start("scripted-effect-heal");
    standalone.publish_module();
    standalone.assert_call("claim_operator", &[]);
    standalone.assert_call("debug_spawn_player_entity", &[&PLAYER.to_string()]);
    prevent_scheduled_regeneration(&standalone, PLAYER);
    give_mana_pool(&standalone, PLAYER);
    standalone.assert_call("debug_set_power", &[&PLAYER.to_string(), "1000"]);

    insert_spell(
        &standalone,
        E_HEAL_SCRIPT_SPELL,
        "Fixture Scripted Heal",
        HEAL_SCRIPT_COST,
    );
    insert_effect(
        &standalone,
        E_HEAL_SCRIPT_SPELL,
        0,
        u32::from(E_SCRIPTED),
        0,
        u32::from(T_TARGET_ANY),
        HEAL_SCRIPT,
    );
    insert_script(
        &standalone,
        HEAL_SCRIPT,
        "fixture.spellscript.heal",
        true,
        "heal(event.target, 15)\ngrant_xp(event.actor, 7)",
    );

    let wolf = spawn_wolf(&standalone);
    prevent_scheduled_regeneration(&standalone, wolf);
    standalone.assert_sql(&format!(
        "UPDATE game_world_entity SET simulation_indexed = false, health = 50, max_health = 1000 WHERE guid = {wolf}"
    ));
    let xp_before = xp(&standalone, PLAYER);

    standalone.assert_call(
        "debug_force_cast_at",
        &[
            &PLAYER.to_string(),
            &E_HEAL_SCRIPT_SPELL.to_string(),
            &wolf.to_string(),
        ],
    );

    assert_eq!(
        health(&standalone, wolf),
        65,
        "the script's heal(event.target, 15) must land on the effect's resolved unit"
    );
    assert_eq!(
        xp(&standalone, PLAYER) - xp_before,
        7,
        "the script's grant_xp(event.actor, 7) must credit the caster"
    );
    assert_eq!(
        power(&standalone, PLAYER),
        1000 - HEAL_SCRIPT_COST,
        "an applied scripted effect still spends the spell's own cost"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_scripted_effect_with_script_id_zero_stays_the_vanilla_no_op() {
    let mut standalone = Standalone::start("scripted-effect-noop");
    standalone.publish_module();
    standalone.assert_call("claim_operator", &[]);
    standalone.assert_call("debug_spawn_player_entity", &[&PLAYER.to_string()]);

    insert_spell(
        &standalone,
        E_NOOP_SCRIPT_ID_ZERO_SPELL,
        "Fixture Scripted Noop",
        0,
    );
    insert_effect(
        &standalone,
        E_NOOP_SCRIPT_ID_ZERO_SPELL,
        0,
        u32::from(E_SCRIPTED),
        0,
        u32::from(T_TARGET_ANY),
        0,
    );

    let wolf = spawn_wolf(&standalone);
    prevent_scheduled_regeneration(&standalone, wolf);
    standalone.assert_sql(&format!(
        "UPDATE game_world_entity SET simulation_indexed = false, health = 50, max_health = 1000 WHERE guid = {wolf}"
    ));
    let xp_before = xp(&standalone, PLAYER);

    standalone.assert_call(
        "debug_force_cast_at",
        &[
            &PLAYER.to_string(),
            &E_NOOP_SCRIPT_ID_ZERO_SPELL.to_string(),
            &wolf.to_string(),
        ],
    );

    assert_eq!(
        health(&standalone, wolf),
        50,
        "no game_script row exists for id 0 — nothing to run"
    );
    assert_eq!(xp(&standalone, PLAYER) - xp_before, 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_missing_or_disabled_script_refuses_the_cast_before_any_cost_is_spent() {
    let mut standalone = Standalone::start("scripted-effect-gate");
    standalone.publish_module();
    standalone.assert_call("claim_operator", &[]);
    standalone.assert_call("debug_spawn_player_entity", &[&PLAYER.to_string()]);
    prevent_scheduled_regeneration(&standalone, PLAYER);
    give_mana_pool(&standalone, PLAYER);
    standalone.assert_call("debug_set_power", &[&PLAYER.to_string(), "1000"]);

    insert_spell(
        &standalone,
        E_GATE_SPELL,
        "Fixture Scripted Gate",
        GATE_SPELL_COST,
    );
    insert_effect(
        &standalone,
        E_GATE_SPELL,
        0,
        u32::from(E_SCRIPTED),
        0,
        u32::from(T_TARGET_ANY),
        GATE_SCRIPT,
    );
    let wolf = spawn_wolf(&standalone);

    let casts = subscribe_with_fence(&standalone, &[&format!(
        "SELECT * FROM game_spell_cast_event_live WHERE caster_guid = {PLAYER} AND spell_id = {E_GATE_SPELL}"
    )]);
    let refused = standalone.call(
        "debug_force_cast_at",
        &[
            &PLAYER.to_string(),
            &E_GATE_SPELL.to_string(),
            &wolf.to_string(),
        ],
    );
    assert!(
        !refused.status.success(),
        "a cast naming a missing script must be refused"
    );
    assert_eq!(
        power(&standalone, PLAYER),
        1000,
        "a refused cast spends nothing"
    );
    fence_subscription(&standalone, &casts);
    assert!(event_rows(&casts, "game_spell_cast_event_live").is_empty());

    insert_script(
        &standalone,
        GATE_SCRIPT,
        "fixture.spellscript.gate",
        false,
        "local x = 1",
    );
    let refused = standalone.call(
        "debug_force_cast_at",
        &[
            &PLAYER.to_string(),
            &E_GATE_SPELL.to_string(),
            &wolf.to_string(),
        ],
    );
    assert!(
        !refused.status.success(),
        "a cast naming a disabled script must be refused"
    );
    assert_eq!(
        power(&standalone, PLAYER),
        1000,
        "a refused cast spends nothing"
    );
    fence_subscription(&standalone, &casts);
    assert!(event_rows(&casts, "game_spell_cast_event_live").is_empty());

    standalone.assert_sql(&format!(
        "UPDATE game_script SET enabled = true WHERE script_id = {GATE_SCRIPT}"
    ));
    standalone.assert_call(
        "debug_force_cast_at",
        &[
            &PLAYER.to_string(),
            &E_GATE_SPELL.to_string(),
            &wolf.to_string(),
        ],
    );
    assert_eq!(power(&standalone, PLAYER), 1000 - GATE_SPELL_COST);
    fence_subscription(&standalone, &casts);
    assert_eq!(event_rows(&casts, "game_spell_cast_event_live").len(), 1);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_failing_scripted_effect_discards_only_its_own_staged_effects() {
    let mut standalone = Standalone::start("scripted-effect-partial-failure");
    standalone.publish_module();
    standalone.assert_call("claim_operator", &[]);
    standalone.assert_call("debug_spawn_player_entity", &[&PLAYER.to_string()]);

    insert_spell(
        &standalone,
        E_PARTIAL_FAILURE_SPELL,
        "Fixture Scripted Partial Failure",
        0,
    );
    insert_effect(
        &standalone,
        E_PARTIAL_FAILURE_SPELL,
        0,
        u32::from(E_ENERGIZE),
        50,
        u32::from(T_SELF),
        0,
    );
    insert_effect(
        &standalone,
        E_PARTIAL_FAILURE_SPELL,
        1,
        u32::from(E_SCRIPTED),
        0,
        u32::from(T_TARGET_ANY),
        FAILING_SCRIPT,
    );
    insert_script(
        &standalone,
        FAILING_SCRIPT,
        "fixture.spellscript.failing",
        true,
        "heal(event.target, 999)\nerror(\"boom\")",
    );

    prevent_scheduled_regeneration(&standalone, PLAYER);
    give_mana_pool(&standalone, PLAYER);
    standalone.assert_call("debug_set_power", &[&PLAYER.to_string(), "1000"]);
    standalone.assert_call("debug_set_power", &[&PLAYER.to_string(), "800"]);
    const FLOOR: u32 = 800;
    let wolf = spawn_wolf(&standalone);
    prevent_scheduled_regeneration(&standalone, wolf);
    standalone.assert_sql(&format!(
        "UPDATE game_world_entity SET simulation_indexed = false, health = 100, max_health = 100000 WHERE guid = {wolf}",
    ));

    standalone.assert_call(
        "debug_force_cast_at",
        &[
            &PLAYER.to_string(),
            &E_PARTIAL_FAILURE_SPELL.to_string(),
            &wolf.to_string(),
        ],
    );

    assert_eq!(
        power(&standalone, PLAYER),
        FLOOR + 50,
        "the sibling ENERGIZE effect must apply regardless of the scripted effect's failure"
    );
    assert_eq!(
        health(&standalone, wolf),
        100,
        "the failed Invocation's staged heal must not commit"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn cooldown_resets_clear_only_eligible_spells_and_start_their_own_timers() {
    let mut shard = Standalone::start("spell-cooldown-resets");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    let cast = |id: u32, family: u8, school: u8| {
        insert_spell(&shard, id, "Cooldown fixture", 0);
        insert_effect(&shard, id, 0, E_SCRIPTED.into(), 0, T_SELF.into(), 0);
        shard.assert_sql(&format!(
            "UPDATE game_spell SET family_name = {family}, school_mask = {school}, \
             cooldown_ms = 600000 WHERE spell_id = {id}"
        ));
        shard.assert_call("debug_cast_at", &["1", &id.to_string(), "1"]);
    };
    let remaining = || {
        let mut ids: Vec<u32> = shard
            .query_rows("SELECT spell_id FROM game_spell_cd WHERE caster_guid = 1")
            .into_iter()
            .map(|row| row["spell_id"].parse().unwrap())
            .collect();
        ids.sort_unstable();
        ids
    };
    cast(50910, 8, 1); // Rogue
    cast(50911, 3, 0x14); // Mage, including Frost
    cast(50912, 3, 4); // Mage, Fire only
    cast(50913, 9, 0x10); // Hunter, Frost
    cast(50914, 8, 1);
    // A timer from another source on a spell with no recovery must survive Preparation.
    shard.assert_sql("UPDATE game_spell SET cooldown_ms = 0 WHERE spell_id = 50914");
    assert_eq!(remaining(), [50910, 50911, 50912, 50913, 50914]);

    cast(14185, 0, 1);
    assert_eq!(remaining(), [14185, 50911, 50912, 50913, 50914]);
    cast(12472, 3, 0x10);
    assert_eq!(remaining(), [12472, 14185, 50912, 50913, 50914]);
    cast(50915, 9, 1);
    shard.assert_sql("UPDATE game_spell SET family_flags = 2048 WHERE spell_id = 50915");
    cast(24531, 0, 1);
    assert_eq!(remaining(), [12472, 14185, 24531, 50912, 50913, 50914]);
    cast(23989, 9, 1);
    assert_eq!(remaining(), [12472, 14185, 23989, 24531, 50912, 50914]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn wyvern_sting_removal_casts_the_matching_damage_aura_from_the_player() {
    use lyracore_shared::spell::taxonomy::{A_PERIODIC_DAMAGE, CAST_FLAG_IGNORE_RESISTANCES};

    let mut shard = Standalone::start("wyvern-sting");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    let wolf = spawn_wolf(&shard);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET simulation_indexed = false WHERE guid = {wolf}"
    ));
    let shed = |spell: u32| {
        shard.assert_call(
            "debug_shed_spell_auras",
            &[&wolf.to_string(), &spell.to_string()],
        );
    };
    let remove_sleep = |sleep: u32, index: u8, caster: u64| {
        shard.assert_call(
            "debug_fill_aura_slots",
            &[&wolf.to_string(), &caster.to_string(), "true", "1"],
        );
        let effect = packed_spell_effect_id(sleep, index);
        shard.assert_sql(&format!(
            "UPDATE game_aura SET spell_id = {sleep}, effect_id = {effect} \
             WHERE target_guid = {wolf} AND spell_id = 9000032"
        ));
        shed(sleep);
    };
    let damage_auras = || {
        shard.query_rows(&format!(
            "SELECT spell_id, caster_guid FROM game_aura WHERE target_guid = {wolf} \
             AND eff_kind = {A_PERIODIC_DAMAGE}"
        ))
    };
    for (sleep, damage) in [(19386, 24131), (24132, 24134), (24133, 24135)] {
        insert_spell(&shard, sleep, "Wyvern Sting", 0);
        insert_spell(&shard, damage, "Wyvern Sting damage", 0);
        shard.assert_sql(&format!(
            "UPDATE game_spell SET duration_ms = 60000, cast_flags = {CAST_FLAG_IGNORE_RESISTANCES} \
             WHERE spell_id = {damage}"
        ));
        insert_effect(
            &shard,
            damage,
            0,
            A_PERIODIC_DAMAGE.into(),
            50,
            T_TARGET_ANY.into(),
            0,
        );
        shard.assert_sql(&format!(
            "UPDATE game_spell_effect SET period_ms = 30000 WHERE spell_id = {damage}"
        ));
        remove_sleep(sleep, 0, PLAYER);
        let rows = damage_auras();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["spell_id"], damage.to_string());
        assert_eq!(rows[0]["caster_guid"], PLAYER.to_string());
        shed(damage);
    }
    remove_sleep(19386, 1, PLAYER);
    remove_sleep(19386, 0, wolf);
    remove_sleep(19386, 0, 999999);
    assert!(damage_auras().is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn zero_mana_full_health_sets_both_vitals_on_the_caster() {
    let mut shard = Standalone::start("zero-mana-full-health");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    prevent_scheduled_regeneration(&shard, PLAYER);
    give_mana_pool(&shard, PLAYER);
    shard.assert_sql(
        "UPDATE game_world_entity SET power = 750, health = 50, max_health = 900 WHERE guid = 1",
    );
    insert_spell(&shard, 23777, "Zero Mana/Full Health", 0);
    insert_effect(&shard, 23777, 0, E_SCRIPTED.into(), 0, T_SELF.into(), 0);
    shard.assert_call("debug_force_cast_at", &["1", "23777", "1"]);
    assert_eq!(health(&shard, PLAYER), 900);
    assert_eq!(power(&shard, PLAYER), 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn hate_to_zero_resets_only_the_hit_units_threat() {
    use lyracore_shared::spell::taxonomy::CAST_FLAG_IGNORE_RESISTANCES;

    let mut shard = Standalone::start("hate-to-zero");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    let caster = spawn_wolf(&shard);
    let other = spawn_wolf(&shard);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET simulation_indexed = false WHERE entry = {TEST_WOLF_ENTRY}"
    ));
    insert_spell(&shard, 9204, "Hate to Zero", 0);
    insert_effect(
        &shard,
        9204,
        0,
        E_SCRIPTED.into(),
        0,
        T_TARGET_ANY.into(),
        0,
    );
    shard.assert_sql(&format!(
        "UPDATE game_spell SET range_yd = 30, cast_flags = {CAST_FLAG_IGNORE_RESISTANCES} WHERE spell_id = 9204"
    ));
    let threat = |guid: u64| {
        shard.query_rows(&format!(
            "SELECT threat FROM game_threat WHERE creature_guid = {caster} AND source_guid = {guid}"
        ))[0]["threat"]
            .parse::<i64>()
            .unwrap()
    };
    for target in [PLAYER, other] {
        shard.assert_call(
            "debug_add_threat",
            &[&caster.to_string(), &target.to_string(), "150"],
        );
        assert_eq!(threat(target), 150);
    }
    insert_spell(&shard, 11920, "Net Guard", 0);
    insert_effect(
        &shard,
        11920,
        0,
        lyracore_shared::spell::taxonomy::A_FLAG.into(),
        0,
        T_TARGET_ANY.into(),
        0,
    );
    shard.assert_sql(&format!(
        "UPDATE game_spell SET range_yd = 30, duration_ms = 60000, cast_flags = {CAST_FLAG_IGNORE_RESISTANCES} WHERE spell_id = 11920"
    ));
    shard.assert_call("debug_force_cast_at", &[&caster.to_string(), "11920", "1"]);
    assert_eq!(threat(PLAYER), 75);
    assert_eq!(threat(other), 150);
    shard.assert_call("debug_force_cast_at", &[&caster.to_string(), "9204", "1"]);
    assert_eq!(threat(PLAYER), 0);
    assert_eq!(threat(other), 150);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn dummy_auras_link_full_trinket_stacks_and_replace_transient_visuals() {
    use lyracore_shared::spell::taxonomy::A_FLAG;

    let mut shard = Standalone::start("linked-dummy-auras");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    let define = |id: u32, stacks: u8| {
        let name = match id {
            24658 | 24659 => "Unstable Power",
            24661 | 24662 => "Restless Strength",
            13138 | 13139 => "Net-o-Matic",
            26234 => "Submerge Visual",
            21107 => "Ragnaros Submerge Fade",
            21859 => "Ragnaros Submerge Effect",
            22646 => "Reckless Charge",
            13360 => "Knockdown",
            _ => unreachable!(),
        };
        insert_spell(&shard, id, name, 0);
        insert_effect(&shard, id, 0, A_FLAG.into(), 0, T_SELF.into(), 0);
        shard.assert_sql(&format!(
            "UPDATE game_spell SET duration_ms = 60000, max_stacks = {stacks} WHERE spell_id = {id}"
        ));
    };
    let held = |id: u32| {
        shard
            .query_rows(&format!(
                "SELECT stacks FROM game_aura WHERE target_guid = 1 AND spell_id = {id}"
            ))
            .first()
            .map(|row| row["stacks"].parse::<u8>().unwrap())
    };
    for (parent, child, cap) in [(24658, 24659, 12), (24661, 24662, 20)] {
        define(parent, 1);
        define(child, cap);
        shard.assert_call("debug_force_cast_at", &["1", &parent.to_string(), "1"]);
        assert_eq!(held(child), Some(cap));
        shard.assert_call("debug_shed_spell_auras", &["1", &parent.to_string()]);
        assert_eq!(held(parent), None);
        assert_eq!(held(child), None);
    }
    for (parent, children, keep) in [
        (13139, &[13138][..], false),
        (26234, &[21107, 21859][..], false),
        (22646, &[13360][..], true),
    ] {
        define(parent, 1);
        for &child in children {
            define(child, 1);
        }
        shard.assert_call("debug_force_cast_at", &["1", &parent.to_string(), "1"]);
        assert_eq!(held(parent), keep.then_some(1));
        for &child in children {
            assert_eq!(held(child), Some(1));
        }
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_multi_effect_hex_fires_each_removal_spell_once() {
    use lyracore_shared::spell::taxonomy::A_FLAG;
    let mut shard = Standalone::start("hex-removal");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    for spell in [12479, 12480, 12483] {
        insert_spell(&shard, spell, "Hex", 0);
        insert_effect(&shard, spell, 0, A_FLAG.into(), 0, T_SELF.into(), 0);
        shard.assert_sql(&format!(
            "UPDATE game_spell SET duration_ms = 60000, max_stacks = 5 WHERE spell_id = {spell}"
        ));
    }
    insert_effect(&shard, 12479, 1, A_FLAG.into(), 0, T_SELF.into(), 0);
    shard.assert_call("debug_force_cast_at", &["1", "12479", "1"]);
    assert_eq!(
        shard
            .query_rows("SELECT id FROM game_aura WHERE spell_id = 12479")
            .len(),
        2
    );
    shard.assert_call("debug_shed_spell_auras", &["1", "12479"]);
    assert!(shard
        .query_rows("SELECT id FROM game_aura WHERE spell_id = 12479")
        .is_empty());
    for child in [12480, 12483] {
        let rows = shard.query_rows(&format!(
            "SELECT stacks FROM game_aura WHERE target_guid = 1 AND spell_id = {child}"
        ));
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["stacks"], "1");
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn snowball_accepts_self_without_a_group_until_resistant() {
    let mut shard = Standalone::start("snowball-resistance");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    insert_spell(&shard, 21343, "Snowball", 0);
    insert_effect(&shard, 21343, 0, E_SCRIPTED.into(), 0, T_SELF.into(), 0);
    insert_spell(&shard, 21167, "Knockdown", 0);
    insert_effect(
        &shard,
        21167,
        0,
        E_SCRIPTED.into(),
        0,
        T_SELF.into(),
        HEAL_SCRIPT,
    );
    insert_script(
        &shard,
        HEAL_SCRIPT,
        "fixture.spellscript.knockdown",
        true,
        "grant_xp(event.actor, 7)",
    );
    let before = xp(&shard, PLAYER);
    shard.assert_call("debug_force_cast_at", &["1", "21343", "1"]);
    assert_eq!(xp(&shard, PLAYER), before + 7);

    shard.assert_call("debug_fill_aura_slots", &["1", "1", "false", "1"]);
    shard.assert_sql("UPDATE game_aura SET spell_id = 21354 WHERE spell_id = 9000000");
    shard.assert_call("debug_force_cast_at", &["1", "21343", "1"]);
    assert_eq!(xp(&shard, PLAYER), before + 7);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn both_dragon_auras_trigger_both_marks_and_strip_bandage_and_stealth() {
    use lyracore_shared::spell::taxonomy::A_STEALTH;

    let mut shard = Standalone::start("dragon-marks");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    // SpellEffects.cpp 1297: the dragon casts on a seated victim who triggers the marks.
    let dragon = spawn_wolf(&shard).to_string();
    for id in [23185, 25044] {
        insert_spell(&shard, id, "Dragon aura", 0);
        insert_effect(&shard, id, 0, E_SCRIPTED.into(), 0, T_TARGET_ANY.into(), 0);
    }
    for (id, amount) in [(25043, 3), (23186, 7)] {
        insert_spell(&shard, id, "Mark child", 0);
        insert_effect(&shard, id, 0, E_SCRIPTED.into(), 0, T_SELF.into(), id);
        insert_script(
            &shard,
            id,
            &format!("fixture.spellscript.mark{id}"),
            true,
            &format!("grant_xp(event.actor, {amount})"),
        );
    }
    insert_spell(&shard, 9000002, "Bandage", 0);
    shard.assert_sql("UPDATE game_spell SET mechanic = 16 WHERE spell_id = 9000002");
    shard.assert_call("debug_fill_aura_slots", &["1", "1", "false", "4"]);
    shard.assert_sql("UPDATE game_aura SET spell_id = 25040 WHERE spell_id = 9000000");
    shard.assert_sql("UPDATE game_aura SET spell_id = 23182 WHERE spell_id = 9000001");
    shard.assert_sql(&format!(
        "UPDATE game_aura SET eff_kind = {A_STEALTH} WHERE spell_id = 9000003"
    ));
    shard.assert_sql("UPDATE game_world_entity SET unit_bytes_1 = 257 WHERE guid = 1");
    let before = xp(&shard, PLAYER);
    shard.assert_call("debug_force_cast_at", &[&dragon, "23185", "1"]);
    assert_eq!(xp(&shard, PLAYER), before + 10);
    assert_eq!(entity(&shard, PLAYER)["unit_bytes_1"], "256");
    assert_eq!(
        shard
            .query_rows("SELECT spell_id FROM game_aura WHERE target_guid = 1")
            .len(),
        2
    );
    shard.assert_call("debug_force_cast_at", &[&dragon, "25044", "1"]);
    assert_eq!(xp(&shard, PLAYER), before + 20);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn wondervolt_clears_all_old_forms_and_rolls_one_self_cast() {
    let mut shard = Standalone::start("winter-wondervolt");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    insert_spell(&shard, 26275, "Winter Wondervolt", 0);
    insert_effect(
        &shard,
        26275,
        0,
        E_SCRIPTED.into(),
        0,
        T_TARGET_ANY.into(),
        0,
    );
    insert_script(
        &shard,
        HEAL_SCRIPT,
        "fixture.spellscript.wondervolt",
        true,
        "grant_xp(event.actor, 7)",
    );
    shard.assert_call("debug_fill_aura_slots", &["1", "1", "false", "5"]);
    for (old, id) in (9000000..).zip([26272, 26157, 26273, 26274]) {
        insert_spell(&shard, id, "Wondervolt form", 0);
        insert_effect(
            &shard,
            id,
            0,
            E_SCRIPTED.into(),
            0,
            T_SELF.into(),
            HEAL_SCRIPT,
        );
        shard.assert_sql(&format!(
            "UPDATE game_aura SET spell_id = {id} WHERE spell_id = {old}"
        ));
    }
    let before = xp(&shard, PLAYER);
    shard.assert_call("debug_force_cast_at", &["1", "26275", "1"]);
    assert_eq!(xp(&shard, PLAYER), before + 7);
    let remaining = shard.query_rows("SELECT spell_id FROM game_aura WHERE target_guid = 1");
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0]["spell_id"], "9000004");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn raid_drains_restore_twice_the_actual_loss_except_on_self() {
    let mut shard = Standalone::start("raid-drains");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    let wolf = spawn_wolf(&shard);
    for guid in [PLAYER, wolf] {
        prevent_scheduled_regeneration(&shard, guid);
        give_mana_pool(&shard, guid);
        shard.assert_call("debug_set_power", &[&guid.to_string(), "100"]);
    }
    for (id, amount) in [(25671, 500), (25755, 250)] {
        insert_spell(&shard, id, "Drain Mana", 0);
        insert_effect(
            &shard,
            id,
            0,
            E_SCRIPTED.into(),
            amount,
            T_TARGET_ANY.into(),
            0,
        );
    }
    shard.assert_call("debug_force_cast_at", &["1", "25671", &wolf.to_string()]);
    assert_eq!(power(&shard, wolf), 0);
    assert_eq!(power(&shard, PLAYER), 300);
    shard.assert_call("debug_force_cast_at", &["1", "25755", "1"]);
    assert_eq!(power(&shard, PLAYER), 50);
}

fn summon_template(shard: &Standalone, entry: u32) {
    shard.insert_row(
        "game_gameobject_template",
        &[("entry", &entry), ("type_id", &5), ("size", &1.0)],
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn wild_ice_block_is_unowned_and_placed_at_the_caster() {
    let mut shard = Standalone::start("ice-block");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    summon_template(&shard, 181247);
    insert_spell(&shard, 28535, "Summon Ice Block", 0);
    insert_effect(&shard, 28535, 0, E_SCRIPTED.into(), 0, T_SELF.into(), 0);
    shard.assert_call("debug_force_cast_at", &["1", "28535", "1"]);
    let blocks = shard.query_rows("SELECT * FROM game_gameobject WHERE template_entry = 181247");
    assert_eq!(blocks.len(), 1);
    let block = &blocks[0];
    let player = entity(&shard, PLAYER);
    for field in ["map_id", "instance_id", "x", "y", "z", "orientation"] {
        assert_eq!(block[field], player[field], "{field}");
    }
    assert_ne!(block["respawn_at_micros"], "0");
    let owners = shard.query_rows(&format!(
        "SELECT owner_guid FROM game_script_object WHERE guid = {}",
        block["guid"]
    ));
    assert_eq!(owners[0]["owner_guid"], "0");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn crystal_prison_replaces_only_the_creature_and_keeps_its_pose_and_caster() {
    let mut shard = Standalone::start("crystal-prison");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    let wolf = spawn_wolf(&shard);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET simulation_indexed = false WHERE guid = {wolf}"
    ));
    let before = entity(&shard, wolf);
    summon_template(&shard, 179644);
    insert_spell(&shard, 23019, "Crystal Prison", 0);
    shard.assert_sql(&format!(
        "UPDATE game_spell SET range_yd = 30, cast_flags = {} WHERE spell_id = 23019",
        lyracore_shared::spell::taxonomy::CAST_FLAG_IGNORE_RESISTANCES
    ));
    // Supply the resolved unit directly so the fixture can exercise the hit
    // without importing the Doomguard and its spell_script_target row.
    insert_effect(
        &shard,
        23019,
        0,
        E_SCRIPTED.into(),
        0,
        T_TARGET_ANY.into(),
        0,
    );
    shard.assert_call("debug_force_cast_at", &["1", "23019", "1"]);
    let prisons = "SELECT * FROM game_gameobject WHERE template_entry = 179644";
    assert!(shard.query_rows(prisons).is_empty());
    shard.assert_call("debug_force_cast_at", &["1", "23019", &wolf.to_string()]);
    assert!(shard
        .query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE guid = {wolf}"
        ))
        .is_empty());
    let rows = shard.query_rows(prisons);
    assert_eq!(rows.len(), 1);
    let prison = &rows[0];
    for field in ["map_id", "instance_id", "x", "y", "z", "orientation"] {
        assert_eq!(prison[field], before[field], "{field}");
    }
    // Crystal Prison reads the live spawn's timer before ForcedDespawn.
    // The fixture configures a delay but has no respawn pending while alive.
    let micros = |value: &str| {
        spacetimedb::Timestamp::parse_from_rfc3339(value)
            .unwrap()
            .to_micros_since_unix_epoch()
    };
    let expiry = prison["respawn_at_micros"].parse::<i64>().unwrap();
    assert_eq!(expiry, 0, "the prison inherits no pending deadline");
    let spawns = shard.query_rows(&format!(
        "SELECT respawn_at FROM game_creature_spawn WHERE guid = {wolf}"
    ));
    assert_eq!(
        micros(&spawns[0]["respawn_at"]) - micros(&prison["created_at"]),
        60_000_000,
        "forced despawn starts the wolf's own respawn timer"
    );
    let owners = shard.query_rows(&format!(
        "SELECT owner_guid FROM game_script_object WHERE guid = {}",
        prison["guid"]
    ));
    assert_eq!(owners[0]["owner_guid"], "1");
}

fn insert_spell(standalone: &Standalone, spell_id: u32, name: &str, cost: u32) {
    standalone.insert_row(
        "game_spell",
        &[
            ("spell_id", &spell_id),
            ("name", &name),
            ("cost", &cost),
            ("school_mask", &1),
        ],
    );
}

#[allow(clippy::too_many_arguments)]
fn insert_effect(
    standalone: &Standalone,
    spell_id: u32,
    effect_index: u8,
    kind: u32,
    base_points: i32,
    target: u32,
    script_id: u32,
) {
    let id = packed_spell_effect_id(spell_id, effect_index);
    standalone.insert_row(
        "game_spell_effect",
        &[
            ("id", &id),
            ("spell_id", &spell_id),
            ("effect_index", &effect_index),
            ("kind", &kind),
            ("base_points", &base_points),
            ("target", &target),
            ("script_id", &script_id),
        ],
    );
}

fn insert_script(standalone: &Standalone, script_id: u32, name: &str, enabled: bool, source: &str) {
    standalone.insert_row(
        "game_script",
        &[
            ("script_id", &script_id),
            ("name", &name),
            ("package", &"fixture.spellscript"),
            ("event", &"on_login"),
            ("enabled", &enabled),
            ("source", &source),
        ],
    );
}

fn spawn_wolf(standalone: &Standalone) -> u64 {
    standalone.assert_call(
        "debug_spawn_at_feet",
        &[&PLAYER.to_string(), &TEST_WOLF_ENTRY.to_string(), "1.0"],
    );
    standalone
        .query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY}"
        ))
        .iter()
        .filter_map(|row| row["guid"].parse::<u64>().ok())
        .max()
        .expect("the spawned wolf must exist")
}

fn entity(standalone: &Standalone, guid: u64) -> SqlRow {
    standalone
        .query_rows(&format!(
            "SELECT * FROM game_world_entity WHERE guid = {guid}"
        ))
        .pop()
        .expect("the entity must be live")
}

fn health(standalone: &Standalone, guid: u64) -> u32 {
    entity(standalone, guid)["health"]
        .parse()
        .expect("health is a number")
}

fn power(standalone: &Standalone, guid: u64) -> u32 {
    entity(standalone, guid)["power"]
        .parse()
        .expect("power is a number")
}

fn prevent_scheduled_regeneration(standalone: &Standalone, guid: u64) {
    let flags = entity(standalone, guid)["unit_flags"]
        .parse::<u32>()
        .expect("unit flags are a number");
    standalone.assert_sql(&format!(
        "UPDATE game_world_entity SET simulation_indexed = false, unit_flags = {}, combat_until_ms = {} WHERE guid = {guid}",
        flags | unit_flags::IN_COMBAT,
        u64::MAX,
    ));
}

fn give_mana_pool(standalone: &Standalone, guid: u64) {
    let bytes = entity(standalone, guid)["unit_bytes_0"]
        .parse::<u32>()
        .expect("unit bytes are a number");
    standalone.assert_sql(&format!(
        "UPDATE game_world_entity SET unit_bytes_0 = {}, max_power = 1000 WHERE guid = {guid}",
        bytes & 0x00FF_FFFF
    ));
}

fn xp(standalone: &Standalone, guid: u64) -> u32 {
    entity(standalone, guid)["xp"]
        .parse()
        .expect("xp is a number")
}

fn world_effect(shard: &Standalone, id: u32, source: i32, value: u32, tag: u8) {
    insert_spell(shard, id, &format!("World effect {id}"), 0);
    insert_effect(shard, id, 0, E_SCRIPTED.into(), 1, T_SELF.into(), 0);
    shard.assert_sql(&format!("UPDATE game_spell SET range_yd = 30, duration_ms = 60000, gcd_ms = 0 WHERE spell_id = {id}"));
    shard.assert_sql(&format!("UPDATE game_spell_effect SET p_0 = {value}, p_0_kind = {tag}, p_1 = {source} WHERE spell_id = {id}"));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn world_summons_spawn_wild_guardian_and_demon_with_distinct_ownership() {
    use lyracore_shared::spell::taxonomy::P_ENTRY;
    let mut shard = Standalone::start("world-summons");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    shard.clear_schedule("game_creature_move_schedule");
    shard.clear_schedule("game_melee_schedule");
    let mut known = std::collections::BTreeSet::new();
    let units = || {
        shard.query_rows(&format!(
            "SELECT * FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY}"
        ))
    };
    for row in units() {
        known.insert(row["guid"].clone());
    }
    for (id, source, owner) in [(22700, 41, "0"), (4073, 42, "1"), (18541, 112, "0")] {
        world_effect(&shard, id, source, TEST_WOLF_ENTRY, P_ENTRY);
        shard.assert_call("debug_force_cast", &["1", &id.to_string()]);
        let created: Vec<_> = units()
            .into_iter()
            .filter(|row| known.insert(row["guid"].clone()))
            .collect();
        assert_eq!(created.len(), 1, "source {source}");
        assert_eq!(created[0]["owner_guid"], owner);
        if source == 112 {
            assert_eq!(created[0]["level"], entity(&shard, PLAYER)["level"]);
        }
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_wild_object_is_removed_only_by_an_activation_whose_effect_mask_allows_it() {
    use lyracore_shared::spell::taxonomy::{P_GAMEOBJECT_ENTRY, P_RAW};
    let mut shard = Standalone::start("world-object-activation");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    summon_template(&shard, 181247);
    world_effect(&shard, 10772, 76, 181247, P_GAMEOBJECT_ENTRY);
    world_effect(&shard, 5094001, 86, 15, P_RAW);
    shard.insert_row(
        "game_spell_script_target",
        &[
            ("id", &1u64),
            ("spell_id", &5094001),
            ("target_type", &0),
            ("target_entry", &181247),
            ("inverse_effect_mask", &1),
        ],
    );
    let active = || {
        shard.query_rows("SELECT guid FROM game_gameobject WHERE template_entry = 181247 AND despawned = false").len()
    };
    shard.assert_call("debug_force_cast", &["1", "10772"]);
    assert_eq!(active(), 1);
    shard.assert_call("debug_force_cast", &["1", "5094001"]);
    assert_eq!(active(), 1);
    shard.assert_sql(
        "UPDATE game_spell_script_target SET inverse_effect_mask = 0 WHERE spell_id = 5094001",
    );
    shard.assert_call("debug_force_cast", &["1", "5094001"]);
    assert_eq!(active(), 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn creature_casts_keep_one_pet_and_place_wild_guardian_and_object_summons() {
    use lyracore_shared::spell::taxonomy::{P_ENTRY, P_GAMEOBJECT_ENTRY};
    let mut shard = Standalone::start("creature-template-summons");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    shard.clear_schedule("game_creature_move_schedule");
    shard.clear_schedule("game_melee_schedule");
    let owner = spawn_wolf(&shard);
    let cast =
        |id: u32| shard.assert_call("debug_force_cast", &[&owner.to_string(), &id.to_string()]);
    let owned = || {
        shard.query_rows(&format!("SELECT guid, level, faction_template FROM game_world_entity WHERE owner_guid = {owner}"))
    };
    world_effect(&shard, 3612, 28, TEST_WOLF_ENTRY, P_ENTRY);
    cast(3612);
    let first = owned();
    assert_eq!(first.len(), 1);
    let caster = entity(&shard, owner);
    assert_eq!(first[0]["level"], caster["level"]);
    assert_eq!(first[0]["faction_template"], caster["faction_template"]);
    cast(3612);
    assert_eq!(owned(), first);
    world_effect(&shard, 3107, 42, TEST_WOLF_ENTRY, P_ENTRY);
    cast(3107);
    assert_eq!(owned().len(), 2);
    let wild = || {
        shard.query_rows(&format!("SELECT guid FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY} AND owner_guid = 0")).len()
    };
    let before = wild();
    world_effect(&shard, 3428, 41, TEST_WOLF_ENTRY, P_ENTRY);
    cast(3428);
    assert_eq!(wild(), before + 1);
    summon_template(&shard, 181247);
    world_effect(&shard, 6464, 76, 181247, P_GAMEOBJECT_ENTRY);
    cast(6464);
    assert_eq!(shard.query_rows("SELECT guid FROM game_gameobject WHERE template_entry = 181247 AND despawned = false").len(),1);
}

fn creature_spell_stage(name: &str) -> (Standalone, u64) {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    shard.clear_schedule("game_creature_move_schedule");
    shard.clear_schedule("game_melee_schedule");
    let caster = spawn_wolf(&shard);
    (shard, caster)
}

fn location_mode(shard: &Standalone, id: u32, mode: u8) {
    shard.insert_row(
        "game_spell_area_mode",
        &[
            ("id", &packed_spell_effect_id(id, 0)),
            ("spell_id", &id),
            ("mode", &mode),
        ],
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn pull_faces_the_caster_but_consume_keeps_the_targets_facing() {
    use lyracore_shared::spell::taxonomy::{P_RAW, T_TARGET_ENEMY};
    let (shard, caster) = creature_spell_stage("creature-pull");
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET orientation = 0 WHERE guid = {caster}"
    ));
    let x: f32 = support::number(&entity(&shard, caster), "x");
    for (id, source, mode, delta, angle) in [
        (15734, 43, 47, 5.0, std::f32::consts::PI),
        (25371, 5, 48, -1.0, 0.75),
    ] {
        world_effect(&shard, id, source, 0, P_RAW);
        location_mode(&shard, id, mode);
        shard.assert_sql(&format!("UPDATE game_spell_effect SET target = {T_TARGET_ENEMY}, radius_yd = {} WHERE spell_id = {id}", f32::abs(delta)));
        shard.assert_sql("UPDATE game_world_entity SET orientation = 0.75 WHERE guid = 1");
        shard.assert_call(
            "debug_force_cast_at",
            &[&caster.to_string(), &id.to_string(), "1"],
        );
        let unit = entity(&shard, PLAYER);
        let at: f32 = support::number(&unit, "x");
        let facing: f32 = support::number(&unit, "orientation");
        assert!(
            (at - x - delta).abs() < 0.02 && (facing - angle).abs() < 0.01,
            "{id} at {at} facing {facing}, caster at {x}"
        );
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn eruption_activates_only_nearby_traps_and_fire_hits_players_around_each_trap() {
    use lyracore_shared::spell::taxonomy::{P_RAW, T_AREA_ENEMY};
    let (shard, caster) = creature_spell_stage("creature-eruption");
    let (gx, gy) = lyracore_shared::spatial::grid_cell(100.0, 100.0);
    let cell = lyracore_shared::spatial::grid_cell_id(gx, gy);
    for guid in [PLAYER, caster] {
        shard.assert_sql(&format!("UPDATE game_world_entity SET map_id = 0, x = 100, y = 100, z = 100, grid_x = {gx}, grid_y = {gy}, cell = {cell}, health = 1000, max_health = 1000 WHERE guid = {guid}"));
    }
    world_effect(&shard, 17731, 86, 5, P_RAW);
    location_mode(&shard, 17731, 52);
    world_effect(&shard, 7897, 7, 0, P_RAW);
    shard.assert_sql("UPDATE game_spell_effect SET radius_yd = 13 WHERE spell_id = 17731");
    shard.assert_sql(&format!("UPDATE game_spell_effect SET target = {T_AREA_ENEMY}, base_points = 100, radius_yd = 30 WHERE spell_id = 7897"));
    for (entry, x) in [(176513u32, 101), (176514, 102), (176515, 120)] {
        shard.assert_call(
            "debug_spawn_gameobject",
            &[
                &entry.to_string(),
                "6",
                "10",
                "0",
                "0",
                &x.to_string(),
                "100",
                "100",
                "0",
                "0",
                "0",
                "0",
            ],
        );
        shard.insert_row(
            "game_gameobject_trap",
            &[
                ("entry", &entry),
                ("spell_id", &7897),
                ("cooldown_secs", &0),
            ],
        );
        shard.insert_row(
            "game_spell_script_target",
            &[
                ("id", &entry),
                ("spell_id", &17731),
                ("target_type", &0),
                ("target_entry", &entry),
            ],
        );
    }
    shard.assert_call("debug_force_cast", &[&caster.to_string(), "17731"]);
    assert_eq!(entity(&shard, PLAYER)["health"], "800");
    assert_eq!(entity(&shard, caster)["health"], "1000");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn creature_blinks_forward_then_charges_the_selected_unit() {
    use lyracore_shared::spell::taxonomy::{E_CHARGE, P_RAW, T_TARGET_ENEMY};
    let (shard, caster) = creature_spell_stage("blink-charge");
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET orientation = 0 WHERE guid = {caster}"
    ));
    let start: f32 = support::number(&entity(&shard, caster), "x");
    world_effect(&shard, 29207, 29, 0, P_RAW);
    location_mode(&shard, 29207, 47);
    shard.assert_sql("UPDATE game_spell_effect SET radius_yd = 20 WHERE spell_id = 29207");
    shard.assert_call("debug_force_cast", &[&caster.to_string(), "29207"]);
    let end: f32 = support::number(&entity(&shard, caster), "x");
    assert!(
        (end - start - 20.0).abs() < 0.02,
        "blink from {start} to {end}"
    );
    insert_spell(&shard, 19196, "Surge", 0);
    insert_effect(
        &shard,
        19196,
        0,
        E_CHARGE.into(),
        1,
        T_TARGET_ENEMY.into(),
        0,
    );
    shard.assert_sql(
        "UPDATE game_spell SET range_yd = 40, is_negative = true WHERE spell_id = 19196",
    );
    shard.assert_call("debug_force_cast_at", &[&caster.to_string(), "19196", "1"]);
    assert_eq!(
        shard
            .query_rows(&format!(
                "SELECT guid FROM game_creature_spline WHERE guid = {caster}"
            ))
            .len(),
        1
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn gyth_evades_with_his_rider_and_the_old_riders_death_cannot_finish_a_retry() {
    use lyracore_shared::spell::taxonomy::P_ENTRY;
    let mut shard = Standalone::start("stadium-retry");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.clear_schedule("game_creature_move_schedule");
    shard.clear_schedule("game_melee_schedule");
    for (entry, name) in [(10162u32, "Nefarius"), (10339, "Gyth"), (10429, "Rend")] {
        shard.insert_row(
            "game_creature_template",
            &[
                ("entry", &entry),
                ("name", &name),
                ("display_id", &1),
                ("level", &60),
                ("health", &100),
                ("faction_template", &14),
                ("creature_type", &1),
                ("scale", &1),
                ("base_attack_time_ms", &2000),
                ("max_level", &60),
                ("max_level_health", &100),
                ("damage_min", &1),
                ("damage_max", &1),
            ],
        );
    }
    shard.assert_call(
        "debug_encounter_spawn_wave",
        &[
            "77", "1", "229", "10162", "1", "164.64", "-443.30", "121.97", "0.0",
        ],
    );
    // Gyth's dismount casts Summon Rend Blackhand, a permanent wild summon.
    world_effect(&shard, 16328, 41, 10429, P_ENTRY);
    shard.assert_sql("UPDATE game_spell SET duration_ms = 0 WHERE spell_id = 16328");
    let units = |entry: u32| {
        shard.query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE instance_id = 77 AND entry = {entry}"
        ))
    };
    let only = |entry| {
        let rows = units(entry);
        assert_eq!(rows.len(), 1, "entry {entry}: {rows:?}");
        rows[0]["guid"].clone()
    };
    let dismount = || {
        shard.assert_call("debug_stadium_finale", &["77"]);
        let gyth = only(10339);
        shard.assert_call("debug_force_cast", &[&gyth, "16328"]);
        (gyth, only(10429))
    };
    // The stadium is field 3 of the Blackrock Spire instance script.
    let stadium_id = 0x8100_0000u32 | (229 << 8) | 3;
    let state = || {
        shard.query_rows(&format!("SELECT state FROM game_encounter_state WHERE instance_id = 77 AND encounter_id = {stadium_id}"))[0]
            ["state"]
            .clone()
    };
    let bosses_left = || {
        shard.query_rows("SELECT bosses_left FROM game_stadium WHERE instance_id = 77")[0]
            ["bosses_left"]
            .clone()
    };

    let (gyth, old_rend) = dismount();
    shard.assert_call("debug_evade_creature", &[&gyth]);
    assert!(units(10339).is_empty());
    assert!(
        units(10429).is_empty(),
        "the dismounted rider survived the wipe"
    );
    assert!(shard
        .query_rows("SELECT instance_id FROM game_stadium WHERE instance_id = 77")
        .is_empty());
    assert_eq!(state(), "3", "failed");

    let (gyth, rend) = dismount();
    assert_ne!(old_rend, rend);
    shard.assert_call("debug_replay_creature_death", &["77", &old_rend, "10429"]);
    assert_eq!(
        bosses_left(),
        "2",
        "stale rider death counted against the retry"
    );
    shard.assert_call("debug_kill_creature", &["0", &gyth]);
    assert_eq!(bosses_left(), "1");
    assert_eq!(state(), "1", "still fighting Rend");
    shard.assert_call("debug_kill_creature", &["0", &rend]);
    assert_eq!(state(), "2", "completed by this attempt's bosses");
}
