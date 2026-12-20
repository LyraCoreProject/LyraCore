mod support;

use lyracore_package_delta::fixture_ids::TEST_WOLF_ENTRY;
use lyracore_package_delta::packed_spell_effect_id;
use lyracore_shared::constants::unit_flags::IN_COMBAT;
use lyracore_shared::spell::taxonomy::{
    A_ABSORB, A_CONTROL, A_MOD_RESISTANCE, A_PERIODIC_DAMAGE, A_PERIODIC_TRIGGER,
    CAST_FLAG_CHANNELED, CAST_FLAG_IGNORE_RESISTANCES, E_DAMAGE, E_INTERRUPT, M_ROOT, P_MECHANIC,
    P_SCHOOL_MASK, T_GROUND_AREA_AT_CASTER, T_SELF, T_TARGET_ENEMY,
};
use lyracore_shared::spell_custom::CHAN_NO_DIST_LIMIT;
use spacetimedb::Timestamp;
use support::{
    actor, event_rows, fence_subscription, number, subscribe_with_fence, Field, Row, Standalone,
    TableSubscription,
};

const CHARACTER: u64 = 1;
const FIRE: u8 = 0x04;
const CHANNEL_AURA: u32 = 5_124_101;
const CHANNELLED_AREA: u32 = 5_124_102;
const SLOW_CAST: u32 = 5_124_103;
const KICK: u32 = 5_124_104;
const BITE: u32 = 5_124_105;
const DAMAGE_CANCELLED_CHANNEL: u32 = 5_124_106;
const SHORT_CHANNEL: u32 = 5_124_107;
const UNSILENCEABLE_CHANNEL: u32 = 5_124_108;
const UNPUSHED_CAST: u32 = 5_124_109;
const SHIELD: u32 = 5_124_110;
const DAMAGE_CANCELLED_CAST: u32 = 5_124_111;
const DAMAGE_BROKEN_ROOT: u32 = 5_124_112;
const PROC_ROOT: u32 = 5_124_113;
const SHEATH_CHANNEL: u32 = 5_124_190;
// vmangos AURA_INTERRUPT_SHEATHING_CANCELS, which Bending Shinbone (8855) names in its channel flags.
const SHEATHING_CANCELS: u32 = 0x200;
// vmangos PROC_FLAG_TAKEN_MELEE_HIT | PROC_FLAG_TAKEN_MELEE_SPELL_HIT.
const TAKEN_MELEE_PROC_FLAGS: u32 = 0x28;
// vmangos spell_template interrupt fields of Fireball 133, Drain Life 689 and First Aid 746.
const FIREBALL_INTERRUPT_FLAGS: u32 = 0x0F;
const DRAIN_LIFE_CHANNEL_FLAGS: u32 = 0x7C0C;
const FIRST_AID_CHANNEL_FLAGS: u32 = 0x3C0E;
const WITHOUT_PUSHBACK_INTERRUPT_FLAGS: u32 = 0x09;
// vmangos spell_template InterruptFlags of Hearthstone 8690.
const HEARTHSTONE_INTERRUPT_FLAGS: u32 = 0x1F;
// AURA_INTERRUPT_DAMAGE_CANCELS, kept in `aura_interrupt` bit 0.
const BREAKS_ON_DAMAGE: u16 = 0x1;
const SHIELD_POINTS: i32 = 1_000_000;
const ALL_SCHOOLS: i32 = 0x7F;
const SLOW_CAST_MS: u32 = 10_000;
const CAST_EVENTS: &str = "SELECT * FROM game_spell_cast_event_live WHERE caster_guid = 1";
// `SpellCastEventKind::Pushback`.
const PUSHBACK: &str = "4";
const PREVENTION_SILENCE: u8 = 1;
const PREVENTION_NONE: u8 = 0;
const SHORT_CHANNEL_MS: u32 = 900;
const KICK_LOCKOUT_MS: u32 = 5_000;
const CHANNEL_DURATION_MS: u32 = 6_000;
const PERIOD_MS: u32 = 1_000;
// A cast at an equal level target misses at most 4% of the time.
const CAST_ATTEMPTS: usize = 20;
const CHARACTER_HEALTH: u32 = 100_000;
const CHARACTER_FACTION: u32 = 9_301;
const WOLF_FACTION: u32 = 9_302;

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_interrupt_ends_a_channel_aura_and_locks_its_school() {
    let (shard, wolf) = stage("interrupt-channel-aura");
    cast_until(&shard, CHARACTER, CHANNEL_AURA, wolf, || {
        !channel_auras(&shard).is_empty()
    });
    assert!(!channel_auras(&shard).is_empty(), "the channel must start");

    cast_until(&shard, wolf, KICK, CHARACTER, || {
        channel_auras(&shard).is_empty()
    });

    assert!(
        channel_auras(&shard).is_empty(),
        "the interrupt must end the channel"
    );
    assert_eq!(locked_schools(&shard), [FIRE]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_interrupt_ends_a_channelled_ground_area_and_locks_its_school() {
    let (shard, wolf) = stage("interrupt-channelled-area");
    cast_area(&shard);
    assert_eq!(areas(&shard).len(), 1, "the channelled area must be placed");

    cast_until(&shard, wolf, KICK, CHARACTER, || areas(&shard).is_empty());

    assert!(
        areas(&shard).is_empty(),
        "the interrupt must end the channelled area"
    );
    assert_eq!(locked_schools(&shard), [FIRE]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn logout_clears_school_lockouts_before_the_next_login() {
    let (shard, wolf) = stage("interrupt-logout");
    begin_cast(&shard, SLOW_CAST, wolf);
    cast_until(&shard, wolf, KICK, CHARACTER, || {
        pending_casts(&shard).is_empty()
    });
    assert_eq!(locked_schools(&shard), [FIRE]);
    shard.assert_call("debug_logout_character", &[&CHARACTER.to_string()]);
    assert!(locked_schools(&shard).is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_interrupt_cancels_a_cast_in_progress_and_locks_its_school() {
    let (shard, wolf) = stage("interrupt-cast-in-progress");
    begin_cast(&shard, SLOW_CAST, wolf);

    cast_until(&shard, wolf, KICK, CHARACTER, || {
        pending_casts(&shard).is_empty()
    });

    assert!(
        pending_casts(&shard).is_empty(),
        "the interrupt must cancel the cast"
    );
    assert_eq!(locked_schools(&shard), [FIRE]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_school_lockout_blocks_only_silenceable_spells_with_a_shared_school_until_expiry() {
    const FROST: u8 = 0x10;
    let (shard, wolf) = stage("interrupt-school-gate");
    shard.assert_sql(&format!(
        "UPDATE game_spell SET duration_ms = 50 WHERE spell_id = {KICK}"
    ));
    begin_cast(&shard, SLOW_CAST, wolf);
    cast_until(&shard, wolf, KICK, CHARACTER, || {
        pending_casts(&shard).is_empty()
    });
    assert_eq!(locked_schools(&shard), [FIRE]);

    // A spell that cannot be silenced remains usable in the locked school.
    shard.assert_call(
        "debug_begin_cast",
        &[
            &CHARACTER.to_string(),
            &UNSILENCEABLE_CHANNEL.to_string(),
            &wolf.to_string(),
        ],
    );
    shard.assert_sql(&format!(
        "UPDATE game_spell SET school_mask = {FROST}, prevention_type = {PREVENTION_SILENCE} \
         WHERE spell_id = {BITE}"
    ));
    shard.assert_call(
        "debug_begin_cast",
        &[&CHARACTER.to_string(), &BITE.to_string(), &wolf.to_string()],
    );

    shard.assert_sql(&format!(
        "UPDATE game_spell SET school_mask = {} WHERE spell_id = {SLOW_CAST}",
        FIRE | FROST
    ));
    let result = shard.call(
        "debug_begin_cast",
        &[
            &CHARACTER.to_string(),
            &SLOW_CAST.to_string(),
            &wolf.to_string(),
        ],
    );
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(
        !result.status.success() && stderr.contains("is locked"),
        "{stderr}"
    );
    shard.assert_call("debug_advance_virtual_clock", &["50000"]);
    begin_cast(&shard, SLOW_CAST, wolf);

    // Interrupting the new cast renews the expired Fire lock and adds Frost.
    cast_until(&shard, wolf, KICK, CHARACTER, || {
        pending_casts(&shard).is_empty()
    });
    let mut schools = locked_schools(&shard);
    schools.sort_unstable();
    assert_eq!(schools, [FIRE, FROST]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_interrupt_without_duration_cancels_the_cast_and_allows_an_immediate_recast() {
    let (shard, wolf) = stage("interrupt-no-duration");
    shard.assert_sql(&format!(
        "UPDATE game_spell SET duration_ms = 0 WHERE spell_id = {KICK}"
    ));
    begin_cast(&shard, SLOW_CAST, wolf);
    cast_until(&shard, wolf, KICK, CHARACTER, || {
        pending_casts(&shard).is_empty()
    });
    assert!(pending_casts(&shard).is_empty());
    assert!(locked_schools(&shard).is_empty());
    begin_cast(&shard, SLOW_CAST, wolf);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_interrupt_on_a_unit_that_is_not_casting_writes_no_lockout() {
    let (shard, wolf) = stage("interrupt-idle-unit");

    for _ in 0..5 {
        shard.assert_call(
            "debug_force_cast_at",
            &[&wolf.to_string(), &KICK.to_string(), &CHARACTER.to_string()],
        );
    }

    assert!(locked_schools(&shard).is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_interrupt_leaves_a_channel_without_silence_prevention_running() {
    let (shard, wolf) = stage("interrupt-unsilenceable-channel");
    cast_until(&shard, CHARACTER, UNSILENCEABLE_CHANNEL, wolf, || {
        !auras_of(&shard, UNSILENCEABLE_CHANNEL).is_empty()
    });
    assert!(
        !auras_of(&shard, UNSILENCEABLE_CHANNEL).is_empty(),
        "the channel must start"
    );

    for _ in 0..5 {
        shard.assert_call(
            "debug_force_cast_at",
            &[&wolf.to_string(), &KICK.to_string(), &CHARACTER.to_string()],
        );
    }

    assert!(!auras_of(&shard, UNSILENCEABLE_CHANNEL).is_empty());
    assert!(locked_schools(&shard).is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_interrupt_leaves_a_cast_that_damage_does_not_push_back_running() {
    let (shard, wolf) = stage("interrupt-unpushed-cast");
    begin_cast(&shard, UNPUSHED_CAST, wolf);

    for _ in 0..5 {
        shard.assert_call(
            "debug_force_cast_at",
            &[&wolf.to_string(), &KICK.to_string(), &CHARACTER.to_string()],
        );
    }

    assert_eq!(pending_casts(&shard).len(), 1);
    assert!(locked_schools(&shard).is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn damage_shortens_a_channel_aura_by_a_second_and_then_by_less() {
    let (shard, wolf) = stage("damage-delays-channel-aura");
    cast_until(&shard, CHARACTER, CHANNEL_AURA, wolf, || {
        !channel_auras(&shard).is_empty()
    });
    let start = channel_end(&shard, CHANNEL_AURA);

    bite_until(&shard, wolf, || channel_end(&shard, CHANNEL_AURA) != start);
    let first = channel_end(&shard, CHANNEL_AURA);
    bite_until(&shard, wolf, || channel_end(&shard, CHANNEL_AURA) != first);
    let second = channel_end(&shard, CHANNEL_AURA);

    assert_eq!((start - first, first - second), (1_000_000, 800_000));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn damage_shortens_a_channelled_ground_area_by_a_second() {
    let (shard, wolf) = stage("damage-delays-channelled-area");
    cast_area(&shard);
    let start = area_end(&shard);

    bite_until(&shard, wolf, || area_end(&shard) != start);

    assert_eq!(start - area_end(&shard), 1_000_000);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn damage_ends_a_channel_with_less_time_left_than_its_delay() {
    let (shard, wolf) = stage("damage-ends-short-channel");
    cast_until(&shard, CHARACTER, SHORT_CHANNEL, wolf, || {
        !auras_of(&shard, SHORT_CHANNEL).is_empty()
    });
    assert!(
        !auras_of(&shard, SHORT_CHANNEL).is_empty(),
        "the channel must start"
    );

    bite_until(&shard, wolf, || auras_of(&shard, SHORT_CHANNEL).is_empty());

    assert!(auras_of(&shard, SHORT_CHANNEL).is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn damage_cancels_a_channel_whose_flags_say_damage_cancels_it() {
    let (shard, wolf) = stage("damage-cancels-channel");
    cast_until(&shard, CHARACTER, DAMAGE_CANCELLED_CHANNEL, wolf, || {
        !auras_of(&shard, DAMAGE_CANCELLED_CHANNEL).is_empty()
    });
    assert!(
        !auras_of(&shard, DAMAGE_CANCELLED_CHANNEL).is_empty(),
        "the channel must start"
    );

    bite_until(&shard, wolf, || {
        auras_of(&shard, DAMAGE_CANCELLED_CHANNEL).is_empty()
    });

    assert!(auras_of(&shard, DAMAGE_CANCELLED_CHANNEL).is_empty());
    assert!(health(&shard, CHARACTER) < CHARACTER_HEALTH);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn damage_leaves_a_cast_without_the_pushback_flag_on_time() {
    let (shard, wolf) = stage("damage-leaves-unpushed-cast");
    begin_cast(&shard, UNPUSHED_CAST, wolf);
    let due = pending_casts(&shard)[0]["scheduled_at"].clone();

    bite_until(&shard, wolf, || {
        health(&shard, CHARACTER) < CHARACTER_HEALTH
    });

    assert!(health(&shard, CHARACTER) < CHARACTER_HEALTH);
    assert_eq!(pending_casts(&shard)[0]["scheduled_at"], due);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn damage_pushes_a_cast_back_a_second_and_then_less_with_each_hit() {
    let (shard, wolf) = stage("damage-pushes-back-cast");
    let events = subscribe_with_fence(&shard, &[CAST_EVENTS]);
    begin_cast(&shard, SLOW_CAST, wolf);
    // Three seconds into the cast, three pushbacks fit below the full cast time.
    for _ in 0..60 {
        shard.assert_call("debug_advance_virtual_clock", &["50000"]);
    }

    for hits in 1..=3 {
        bite_until(&shard, wolf, || pushbacks(&shard, &events).len() == hits);
    }

    assert_eq!(pushbacks(&shard, &events), [1000, 800, 600]);
    assert_eq!(pending_casts(&shard).len(), 1);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_hit_on_a_cast_with_its_full_cast_time_left_pushes_it_back_nothing() {
    let (shard, wolf) = stage("damage-pushback-capped");
    let events = subscribe_with_fence(&shard, &[CAST_EVENTS]);
    begin_cast(&shard, SLOW_CAST, wolf);

    bite_until(&shard, wolf, || !pushbacks(&shard, &events).is_empty());

    assert_eq!(pushbacks(&shard, &events), [0]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_hit_a_shield_absorbs_whole_cancels_a_cast_that_damage_cancels() {
    let (shard, wolf) = stage("absorbed-hit-cancels-cast");
    let raised = raise_shield(&shard);
    begin_cast(&shard, DAMAGE_CANCELLED_CAST, wolf);

    bite_until(&shard, wolf, || pending_casts(&shard).is_empty());

    assert!(pending_casts(&shard).is_empty());
    assert!(shield_left(&shard) < raised, "a bite must land");
    assert_eq!(health(&shard, CHARACTER), CHARACTER_HEALTH);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_hit_a_shield_absorbs_whole_pushes_back_no_cast() {
    let (shard, wolf) = stage("absorbed-hit-pushes-back-nothing");
    let events = subscribe_with_fence(&shard, &[CAST_EVENTS]);
    let raised = raise_shield(&shard);
    begin_cast(&shard, SLOW_CAST, wolf);
    for _ in 0..60 {
        shard.assert_call("debug_advance_virtual_clock", &["50000"]);
    }

    bite_until(&shard, wolf, || shield_left(&shard) < raised);

    assert!(shield_left(&shard) < raised, "a bite must land");
    assert_eq!(health(&shard, CHARACTER), CHARACTER_HEALTH);
    assert_eq!(pending_casts(&shard).len(), 1);
    assert!(pushbacks(&shard, &events).is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_hit_a_shield_absorbs_whole_breaks_an_aura_that_damage_breaks() {
    let (shard, wolf) = stage("absorbed-hit-breaks-aura");
    let raised = raise_shield(&shard);
    root_character(&shard, wolf, DAMAGE_BROKEN_ROOT);

    bite_until(&shard, wolf, || {
        roots(&shard, DAMAGE_BROKEN_ROOT).is_empty()
    });

    assert!(roots(&shard, DAMAGE_BROKEN_ROOT).is_empty());
    assert!(shield_left(&shard) < raised, "a bite must land");
    assert_eq!(health(&shard, CHARACTER), CHARACTER_HEALTH);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_hit_a_shield_absorbs_whole_leaves_a_root_whose_spell_has_proc_flags() {
    let (shard, wolf) = stage("absorbed-hit-keeps-proc-root");
    let raised = raise_shield(&shard);
    root_character(&shard, wolf, PROC_ROOT);

    bite_until(&shard, wolf, || shield_left(&shard) < raised);

    assert!(shield_left(&shard) < raised, "a bite must land");
    assert_eq!(roots(&shard, PROC_ROOT).len(), 1);
}

const OWN_AURA_STRIKE: u32 = 5_124_301;
const BITE_TREATED_AS_PERIODIC: u32 = 5_124_302;
const CONSECRATION_AREA: u32 = 5_124_303;
const QUIET_AREA: u32 = 5_124_306;
const BLIZZARD_AREA: u32 = 5_124_307;
// vmangos SPELL_ATTR_EX2_NO_INITIAL_THREAT, kept in `attributes_ex_2`.
const SPELL_ATTR_EX2_NO_INITIAL_THREAT: u32 = 0x0040_0000;
const RESISTED_BITE: u32 = 5_124_304;
const BOLT_CHANNEL: u32 = 5_124_305;
// vmangos SPELL_ATTR_EX3_TREAT_AS_PERIODIC, kept in `attributes_ex_3`.
const SPELL_ATTR_EX3_TREAT_AS_PERIODIC: u32 = 0x0200_0000;

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_spell_hit_a_shield_absorbs_whole_puts_both_units_in_combat() {
    let (shard, wolf) = stage("absorbed-hit-enters-combat");
    let raised = raise_shield(&shard);
    assert!(!in_combat(&shard, CHARACTER) && !in_combat(&shard, wolf));

    bite_until(&shard, wolf, || shield_left(&shard) < raised);

    assert!(shield_left(&shard) < raised, "a bite must land");
    assert_eq!(health(&shard, CHARACTER), CHARACTER_HEALTH);
    assert!(in_combat(&shard, CHARACTER));
    assert!(in_combat(&shard, wolf));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_spell_dealt_as_periodic_damage_a_shield_absorbs_whole_puts_neither_unit_in_combat() {
    let (shard, wolf) = stage("absorbed-periodic-hit-no-combat");
    insert_spell(
        &shard,
        BITE_TREATED_AS_PERIODIC,
        &[("attributes_ex_3", &SPELL_ATTR_EX3_TREAT_AS_PERIODIC)],
        &[
            ("kind", &E_DAMAGE),
            ("target", &T_TARGET_ENEMY),
            ("base_points", &10),
        ],
    );
    let raised = raise_shield(&shard);

    cast_until(&shard, wolf, BITE_TREATED_AS_PERIODIC, CHARACTER, || {
        shield_left(&shard) < raised
    });

    assert!(shield_left(&shard) < raised, "a bite must land");
    assert!(!in_combat(&shard, CHARACTER));
    assert!(!in_combat(&shard, wolf));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_hit_that_lands_leaves_an_aura_of_its_own_spell_that_damage_breaks() {
    let (shard, wolf) = stage("landed-hit-spares-own-aura");
    insert_own_aura_strike(&shard);
    root_character(&shard, wolf, OWN_AURA_STRIKE);
    let first = roots(&shard, OWN_AURA_STRIKE);
    let hurt = health(&shard, CHARACTER);

    cast_until(&shard, wolf, OWN_AURA_STRIKE, CHARACTER, || {
        health(&shard, CHARACTER) < hurt
    });

    assert!(
        health(&shard, CHARACTER) < hurt,
        "the second strike must land"
    );
    assert_eq!(roots(&shard, OWN_AURA_STRIKE), first);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_hit_a_shield_absorbs_whole_leaves_an_aura_of_its_own_spell_that_damage_breaks() {
    let (shard, wolf) = stage("absorbed-hit-spares-own-aura");
    insert_own_aura_strike(&shard);
    raise_shield(&shard);
    root_character(&shard, wolf, OWN_AURA_STRIKE);
    let first = roots(&shard, OWN_AURA_STRIKE);
    let absorbed_so_far = shield_left(&shard);

    cast_until(&shard, wolf, OWN_AURA_STRIKE, CHARACTER, || {
        shield_left(&shard) < absorbed_so_far
    });

    assert!(
        shield_left(&shard) < absorbed_so_far,
        "the second strike must land"
    );
    assert_eq!(roots(&shard, OWN_AURA_STRIKE), first);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_spell_hit_on_a_godmode_unit_that_a_shield_takes_whole_enters_no_combat() {
    let (shard, wolf) = stage("absorbed-hit-godmode-no-combat");
    let raised = raise_shield(&shard);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET godmode = true WHERE guid = {CHARACTER}"
    ));

    bite_until(&shard, wolf, || shield_left(&shard) < raised);

    assert!(shield_left(&shard) < raised, "a bite must land");
    assert!(!in_combat(&shard, CHARACTER));
    assert!(!in_combat(&shard, wolf));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_spell_hit_that_resistance_reduces_to_nothing_puts_both_units_in_combat() {
    let (shard, wolf) = stage("resisted-hit-enters-combat");
    insert_spell(
        &shard,
        RESISTED_BITE,
        &[("cast_flags", &0u32)],
        &[
            ("kind", &E_DAMAGE),
            ("target", &T_TARGET_ENEMY),
            ("base_points", &1),
        ],
    );
    shard.assert_call(
        "debug_fill_aura_slots",
        &[&CHARACTER.to_string(), "1", "false", "1"],
    );
    shard.assert_sql(&format!(
        "UPDATE game_aura SET eff_kind = {A_MOD_RESISTANCE}, amount = 1000, eff_p0 = {FIRE} \
         WHERE target_guid = {CHARACTER}"
    ));
    let wolf_casts = format!("SELECT * FROM game_spell_cast_event_live WHERE caster_guid = {wolf}");
    let events = subscribe_with_fence(&shard, &[wolf_casts.as_str()]);
    let wolf_guid = wolf.to_string();

    // A resist takes at most three quarters, so only a 1-point hit can be resisted to nothing.
    let mut fully_resisted = false;
    for _ in 0..CAST_ATTEMPTS * 2 {
        leave_combat(&shard, CHARACTER);
        leave_combat(&shard, wolf);
        shard.assert_call(
            "debug_force_cast_at",
            &[
                &wolf_guid,
                &RESISTED_BITE.to_string(),
                &CHARACTER.to_string(),
            ],
        );
        fence_subscription(&shard, &events);
        fully_resisted = event_rows(&events, "game_spell_cast_event_live")
            .iter()
            .any(|row| row["kind"] == "2" && row["damage"] == "0" && row["resisted"] != "0");
        if fully_resisted {
            break;
        }
    }

    assert!(fully_resisted, "a bite must be resisted to nothing");
    assert!(in_combat(&shard, CHARACTER));
    assert!(in_combat(&shard, wolf));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_ground_area_tick_of_a_spell_without_threat_attributes_puts_both_units_in_combat() {
    let (shard, wolf) = stage("consecration-area-tick-combat");
    insert_area_spell(&shard, CONSECRATION_AREA, &[]);
    cast_area_spell(&shard, CONSECRATION_AREA);

    tick_ground_areas(&shard);

    assert!(health(&shard, wolf) < 100_000, "the area must tick");
    assert!(in_combat(&shard, CHARACTER));
    assert!(in_combat(&shard, wolf));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_ground_area_tick_of_a_spell_with_no_initial_threat_enters_no_combat() {
    let (shard, wolf) = stage("quiet-area-tick-no-combat");
    insert_area_spell(
        &shard,
        QUIET_AREA,
        &[("attributes_ex_2", &SPELL_ATTR_EX2_NO_INITIAL_THREAT)],
    );
    cast_area_spell(&shard, QUIET_AREA);

    tick_ground_areas(&shard);

    assert!(health(&shard, wolf) < 100_000, "the area must tick");
    assert!(!in_combat(&shard, CHARACTER));
    assert!(!in_combat(&shard, wolf));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_ground_area_tick_of_a_channelled_spell_with_no_initial_threat_puts_both_units_in_combat() {
    let (shard, wolf) = stage("blizzard-area-tick-combat");
    insert_area_spell(
        &shard,
        BLIZZARD_AREA,
        &[
            (
                "cast_flags",
                &(CAST_FLAG_IGNORE_RESISTANCES | CAST_FLAG_CHANNELED),
            ),
            ("channel_interrupt_flags", &DRAIN_LIFE_CHANNEL_FLAGS),
            ("prevention_type", &PREVENTION_SILENCE),
            ("attributes_ex_2", &SPELL_ATTR_EX2_NO_INITIAL_THREAT),
        ],
    );
    cast_area_spell(&shard, BLIZZARD_AREA);

    tick_ground_areas(&shard);

    assert!(health(&shard, wolf) < 100_000, "the area must tick");
    assert!(in_combat(&shard, CHARACTER));
    assert!(in_combat(&shard, wolf));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_bolt_that_a_channels_periodic_trigger_casts_puts_both_units_in_combat() {
    let (shard, wolf) = stage("periodic-trigger-bolt-combat");
    insert_spell(
        &shard,
        BOLT_CHANNEL,
        &[
            ("duration_ms", &CHANNEL_DURATION_MS),
            (
                "cast_flags",
                &(CAST_FLAG_IGNORE_RESISTANCES | CAST_FLAG_CHANNELED),
            ),
            ("interrupt_flags", &FIREBALL_INTERRUPT_FLAGS),
            ("channel_interrupt_flags", &DRAIN_LIFE_CHANNEL_FLAGS),
            ("prevention_type", &PREVENTION_SILENCE),
            ("custom_flags", &CHAN_NO_DIST_LIMIT),
        ],
        &[
            ("kind", &A_PERIODIC_TRIGGER),
            ("target", &T_TARGET_ENEMY),
            ("period_ms", &PERIOD_MS),
            ("trigger_spell", &BITE),
        ],
    );
    cast_until(&shard, CHARACTER, BOLT_CHANNEL, wolf, || {
        !auras_of(&shard, BOLT_CHANNEL).is_empty()
    });
    assert!(
        !auras_of(&shard, BOLT_CHANNEL).is_empty(),
        "the channel must start"
    );
    leave_combat(&shard, CHARACTER);
    leave_combat(&shard, wolf);

    for _ in 0..4 {
        tick_ground_areas(&shard);
        if health(&shard, wolf) < 100_000 {
            break;
        }
    }

    assert!(health(&shard, wolf) < 100_000, "a bolt must land");
    assert!(in_combat(&shard, CHARACTER));
    assert!(in_combat(&shard, wolf));
}

fn insert_area_spell(shard: &Standalone, spell_id: u32, fields: &[Field]) {
    let mut spell: Vec<Field> = vec![("duration_ms", &CHANNEL_DURATION_MS)];
    spell.extend_from_slice(fields);
    insert_spell(
        shard,
        spell_id,
        &spell,
        &[
            ("kind", &A_PERIODIC_DAMAGE),
            ("target", &T_GROUND_AREA_AT_CASTER),
            ("base_points", &10),
            ("period_ms", &PERIOD_MS),
            ("radius_yd", &10.0),
        ],
    );
}

fn tick_ground_areas(shard: &Standalone) {
    shard.assert_call("debug_advance_roll_batch", &["22"]);
}

// A strike that deals damage and roots its target with an Aura that damage breaks.
fn insert_own_aura_strike(shard: &Standalone) {
    insert_spell(
        shard,
        OWN_AURA_STRIKE,
        &[
            ("duration_ms", &CHANNEL_DURATION_MS),
            ("aura_interrupt", &BREAKS_ON_DAMAGE),
        ],
        &[
            ("kind", &E_DAMAGE),
            ("target", &T_TARGET_ENEMY),
            ("base_points", &10),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(OWN_AURA_STRIKE, 1)),
            ("spell_id", &OWN_AURA_STRIKE),
            ("effect_index", &1u8),
            ("kind", &A_CONTROL),
            ("target", &T_TARGET_ENEMY),
            ("p_0", &M_ROOT),
            ("p_0_kind", &P_MECHANIC),
        ],
    );
}

fn unit_flags(shard: &Standalone, guid: u64) -> u32 {
    number(
        &shard.query_rows(&format!(
            "SELECT unit_flags FROM game_world_entity WHERE guid = {guid}"
        ))[0],
        "unit_flags",
    )
}

fn in_combat(shard: &Standalone, guid: u64) -> bool {
    unit_flags(shard, guid) & IN_COMBAT != 0
}

fn leave_combat(shard: &Standalone, guid: u64) {
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET unit_flags = {}, combat_until_ms = 0 WHERE guid = {guid}",
        unit_flags(shard, guid) & !IN_COMBAT
    ));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn sheathing_ends_a_channel_that_sheathing_cancels_even_without_a_change() {
    let (shard, _wolf) = stage("sheath-channel");
    insert_spell(
        &shard,
        SHEATH_CHANNEL,
        &[
            ("duration_ms", &CHANNEL_DURATION_MS),
            ("cast_flags", &CAST_FLAG_CHANNELED),
            ("channel_interrupt_flags", &SHEATHING_CANCELS),
        ],
        &[
            (
                "kind",
                &lyracore_shared::spell::taxonomy::A_MOD_HEALTH_REGEN_PCT,
            ),
            ("target", &T_SELF),
            ("period_ms", &PERIOD_MS),
        ],
    );
    // insert_spell names every fixture negative; a self-cast regen channel is positive.
    shard.assert_sql(&format!(
        "UPDATE game_spell SET is_negative = false WHERE spell_id = {SHEATH_CHANNEL}"
    ));
    let channel = |flags: u32| {
        shard.assert_sql(&format!(
            "UPDATE game_spell SET channel_interrupt_flags = {flags} WHERE spell_id = {SHEATH_CHANNEL}"
        ));
        shard.assert_call(
            "debug_force_cast",
            &[&CHARACTER.to_string(), &SHEATH_CHANNEL.to_string()],
        );
        assert!(
            !auras_of(&shard, SHEATH_CHANNEL).is_empty(),
            "the channel runs"
        );
    };
    let sheathe = |state: &str| shard.assert_call("gw_set_sheathed", &[&actor(CHARACTER), state]);

    channel(DRAIN_LIFE_CHANNEL_FLAGS);
    sheathe("1");
    assert!(
        !auras_of(&shard, SHEATH_CHANNEL).is_empty(),
        "a channel without the flag runs on"
    );
    shard.assert_call(
        "debug_shed_spell_auras",
        &[&CHARACTER.to_string(), &SHEATH_CHANNEL.to_string()],
    );

    channel(SHEATHING_CANCELS);
    sheathe("1");
    assert!(
        auras_of(&shard, SHEATH_CHANNEL).is_empty(),
        "vmangos HandleSetSheathedOpcode ends it even when the state is already melee"
    );
}

fn stage(name: &str) -> (Standalone, u64) {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    shard.assert_call("debug_spawn_player_entity", &[&CHARACTER.to_string()]);
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    shard.assert_call(
        "debug_spawn_at_feet",
        &[&CHARACTER.to_string(), &TEST_WOLF_ENTRY.to_string(), "1.0"],
    );
    shard.clear_schedule("game_creature_move_schedule");
    shard.clear_schedule("game_melee_schedule");
    let wolf = shard
        .query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY}"
        ))
        .iter()
        .filter_map(|row| row["guid"].parse::<u64>().ok())
        .max()
        .expect("the spawned wolf must exist");
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET godmode = false, level = 60, \
         health = {CHARACTER_HEALTH}, max_health = {CHARACTER_HEALTH} WHERE guid = {CHARACTER}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET simulation_indexed = false, level = 60, \
         health = 100000, max_health = 100000 WHERE guid = {wolf}"
    ));
    hostile_factions(&shard, wolf);
    let channelled = CAST_FLAG_IGNORE_RESISTANCES | CAST_FLAG_CHANNELED;
    let channel_aura_effect: &[Field] = &[
        ("kind", &A_PERIODIC_DAMAGE),
        ("target", &T_TARGET_ENEMY),
        ("base_points", &10),
        ("period_ms", &PERIOD_MS),
    ];
    insert_drain_life_channel(
        &shard,
        CHANNEL_AURA,
        CHANNEL_DURATION_MS,
        channel_aura_effect,
    );
    insert_drain_life_channel(&shard, SHORT_CHANNEL, SHORT_CHANNEL_MS, channel_aura_effect);
    insert_spell(
        &shard,
        DAMAGE_CANCELLED_CHANNEL,
        &[
            ("duration_ms", &CHANNEL_DURATION_MS),
            ("cast_flags", &channelled),
            ("channel_interrupt_flags", &FIRST_AID_CHANNEL_FLAGS),
            ("prevention_type", &PREVENTION_SILENCE),
        ],
        channel_aura_effect,
    );
    insert_spell(
        &shard,
        UNSILENCEABLE_CHANNEL,
        &[
            ("duration_ms", &CHANNEL_DURATION_MS),
            ("cast_flags", &channelled),
            ("channel_interrupt_flags", &DRAIN_LIFE_CHANNEL_FLAGS),
            ("prevention_type", &PREVENTION_NONE),
        ],
        channel_aura_effect,
    );
    insert_drain_life_channel(
        &shard,
        CHANNELLED_AREA,
        CHANNEL_DURATION_MS,
        &[
            ("kind", &A_PERIODIC_DAMAGE),
            ("target", &T_GROUND_AREA_AT_CASTER),
            ("base_points", &10),
            ("period_ms", &PERIOD_MS),
            ("radius_yd", &10.0),
        ],
    );
    let damage_effect: &[Field] = &[
        ("kind", &E_DAMAGE),
        ("target", &T_TARGET_ENEMY),
        ("base_points", &10),
    ];
    insert_spell(
        &shard,
        SLOW_CAST,
        &[
            ("cast_time_ms", &SLOW_CAST_MS),
            ("interrupt_flags", &FIREBALL_INTERRUPT_FLAGS),
            ("prevention_type", &PREVENTION_SILENCE),
        ],
        damage_effect,
    );
    insert_spell(
        &shard,
        UNPUSHED_CAST,
        &[
            ("cast_time_ms", &10_000),
            ("interrupt_flags", &WITHOUT_PUSHBACK_INTERRUPT_FLAGS),
            ("prevention_type", &PREVENTION_SILENCE),
        ],
        damage_effect,
    );
    insert_spell(
        &shard,
        DAMAGE_CANCELLED_CAST,
        &[
            ("cast_time_ms", &SLOW_CAST_MS),
            ("interrupt_flags", &HEARTHSTONE_INTERRUPT_FLAGS),
            ("prevention_type", &PREVENTION_NONE),
        ],
        damage_effect,
    );
    insert_spell(
        &shard,
        DAMAGE_BROKEN_ROOT,
        &[
            ("duration_ms", &CHANNEL_DURATION_MS),
            ("aura_interrupt", &BREAKS_ON_DAMAGE),
        ],
        &[
            ("kind", &A_CONTROL),
            ("target", &T_TARGET_ENEMY),
            ("p_0", &M_ROOT),
            ("p_0_kind", &P_MECHANIC),
        ],
    );
    insert_spell(
        &shard,
        PROC_ROOT,
        &[
            ("duration_ms", &CHANNEL_DURATION_MS),
            ("aura_interrupt", &BREAKS_ON_DAMAGE),
            ("proc_flags", &TAKEN_MELEE_PROC_FLAGS),
        ],
        &[
            ("kind", &A_CONTROL),
            ("target", &T_TARGET_ENEMY),
            ("p_0", &M_ROOT),
            ("p_0_kind", &P_MECHANIC),
        ],
    );
    insert_spell(&shard, BITE, &[("prevention_type", &2u8)], damage_effect);
    insert_spell(
        &shard,
        KICK,
        &[("duration_ms", &KICK_LOCKOUT_MS)],
        &[("kind", &E_INTERRUPT), ("target", &T_TARGET_ENEMY)],
    );
    (shard, wolf)
}

// An enemy spell picks only hostile units, and the bare Standalone has no faction rows.
fn hostile_factions(shard: &Standalone, wolf: u64) {
    shard.insert_rows(
        "game_faction_template",
        &[
            &[
                ("id", &CHARACTER_FACTION),
                ("faction", &CHARACTER_FACTION),
                ("faction_group", &1),
                ("friend_group", &1),
                ("enemy_group", &2),
            ],
            &[
                ("id", &WOLF_FACTION),
                ("faction", &WOLF_FACTION),
                ("faction_group", &2),
                ("friend_group", &2),
                ("enemy_group", &1),
            ],
        ],
    );
    for (guid, faction) in [(CHARACTER, CHARACTER_FACTION), (wolf, WOLF_FACTION)] {
        shard.assert_sql(&format!(
            "UPDATE game_world_entity SET faction_template = {faction} WHERE guid = {guid}"
        ));
    }
}

// A zero range skips the range check, and without a speed a direct hit lands in its cast.
fn insert_spell(shard: &Standalone, spell_id: u32, spell: &[Field], effect: &[Field]) {
    let name = format!("Interrupt fixture {spell_id}");
    let mut spell_row: Vec<Field> = vec![
        ("spell_id", &spell_id),
        ("name", &name),
        ("school_mask", &FIRE),
        ("range_yd", &0),
        ("is_negative", &true),
        ("gcd_ms", &0),
        ("cooldown_ms", &0),
    ];
    if !spell.iter().any(|(column, _)| *column == "cast_flags") {
        spell_row.push(("cast_flags", &CAST_FLAG_IGNORE_RESISTANCES));
    }
    spell_row.extend_from_slice(spell);
    shard.insert_row("game_spell", &spell_row);
    let effect_id = packed_spell_effect_id(spell_id, 0);
    let mut effect_row: Vec<Field> = vec![("id", &effect_id), ("spell_id", &spell_id)];
    effect_row.extend_from_slice(effect);
    shard.insert_row("game_spell_effect", &effect_row);
}

fn insert_drain_life_channel(
    shard: &Standalone,
    spell_id: u32,
    duration_ms: u32,
    effect: &[Field],
) {
    insert_spell(
        shard,
        spell_id,
        &[
            ("duration_ms", &duration_ms),
            (
                "cast_flags",
                &(CAST_FLAG_IGNORE_RESISTANCES | CAST_FLAG_CHANNELED),
            ),
            ("interrupt_flags", &FIREBALL_INTERRUPT_FLAGS),
            ("channel_interrupt_flags", &DRAIN_LIFE_CHANNEL_FLAGS),
            ("prevention_type", &PREVENTION_SILENCE),
        ],
        effect,
    );
}

fn roots(shard: &Standalone, spell_id: u32) -> Vec<Row> {
    shard.query_rows(&format!(
        "SELECT id FROM game_aura WHERE target_guid = {CHARACTER} AND spell_id = {spell_id}"
    ))
}

fn root_character(shard: &Standalone, wolf: u64, spell_id: u32) {
    cast_until(shard, wolf, spell_id, CHARACTER, || {
        !roots(shard, spell_id).is_empty()
    });
    assert!(!roots(shard, spell_id).is_empty(), "the root must land");
    // An Aura survives damage in the Durable Request that applies it.
    shard.assert_call("debug_advance_virtual_clock", &["50000"]);
}

fn raise_shield(shard: &Standalone) -> i32 {
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &SHIELD),
            ("name", &"Interrupt fixture shield"),
            ("duration_ms", &600_000),
            ("spell_level", &1),
            ("gcd_ms", &0),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(SHIELD, 0)),
            ("spell_id", &SHIELD),
            ("kind", &A_ABSORB),
            ("base_points", &SHIELD_POINTS),
            ("target", &T_SELF),
            ("p_0", &ALL_SCHOOLS),
            ("p_0_kind", &P_SCHOOL_MASK),
        ],
    );
    shard.assert_call(
        "debug_force_cast",
        &[&CHARACTER.to_string(), &SHIELD.to_string()],
    );
    let raised = shield_left(shard);
    assert!(raised > 0, "the shield must be up");
    raised
}

fn shield_left(shard: &Standalone) -> i32 {
    number(
        &shard.query_rows(&format!(
            "SELECT amount_remaining FROM game_aura WHERE target_guid = {CHARACTER} \
             AND spell_id = {SHIELD}"
        ))[0],
        "amount_remaining",
    )
}

fn pushbacks(shard: &Standalone, events: &TableSubscription) -> Vec<u32> {
    fence_subscription(shard, events);
    event_rows(events, "game_spell_cast_event_live")
        .into_iter()
        .filter(|row| row["kind"] == PUSHBACK)
        .map(|row| number(&row, "delay_ms"))
        .collect()
}

// A miss changes nothing, so a cast repeats until its outcome shows.
fn cast_until(
    shard: &Standalone,
    caster: u64,
    spell_id: u32,
    target: u64,
    landed: impl Fn() -> bool,
) {
    for _ in 0..CAST_ATTEMPTS {
        shard.assert_call(
            "debug_force_cast_at",
            &[
                &caster.to_string(),
                &spell_id.to_string(),
                &target.to_string(),
            ],
        );
        if landed() {
            return;
        }
    }
}

fn cast_area(shard: &Standalone) {
    cast_area_spell(shard, CHANNELLED_AREA);
}

fn cast_area_spell(shard: &Standalone, spell_id: u32) {
    let row = shard
        .query_rows(&format!(
            "SELECT x, y, z FROM game_world_entity WHERE guid = {CHARACTER}"
        ))
        .remove(0);
    shard.assert_call(
        "debug_cast_spell_at",
        &[
            &CHARACTER.to_string(),
            &spell_id.to_string(),
            "0",
            &number::<f32>(&row, "x").to_string(),
            &number::<f32>(&row, "y").to_string(),
            &number::<f32>(&row, "z").to_string(),
        ],
    );
}

fn begin_cast(shard: &Standalone, spell_id: u32, target: u64) {
    shard.assert_call(
        "debug_begin_cast",
        &[
            &CHARACTER.to_string(),
            &spell_id.to_string(),
            &target.to_string(),
        ],
    );
    assert_eq!(
        pending_casts(shard).len(),
        1,
        "the cast must be in progress"
    );
}

// A miss deals no damage, so the wolf bites the Character until the hit shows.
fn bite_until(shard: &Standalone, wolf: u64, landed: impl Fn() -> bool) {
    cast_until(shard, wolf, BITE, CHARACTER, landed);
}

fn channel_auras(shard: &Standalone) -> Vec<Row> {
    auras_of(shard, CHANNEL_AURA)
}

fn auras_of(shard: &Standalone, spell_id: u32) -> Vec<Row> {
    shard.query_rows(&format!(
        "SELECT id, expires_at FROM game_aura WHERE caster_guid = {CHARACTER} AND spell_id = {spell_id}"
    ))
}

fn channel_end(shard: &Standalone, spell_id: u32) -> i64 {
    auras_of(shard, spell_id)
        .iter()
        .map(|row| timestamp(&row["expires_at"]))
        .max()
        .expect("the channel must run")
}

fn area_end(shard: &Standalone) -> i64 {
    let rows = shard.query_rows(&format!(
        "SELECT expires_at FROM game_ground_area WHERE caster_guid = {CHARACTER}"
    ));
    assert_eq!(rows.len(), 1, "the channelled area must run");
    timestamp(&rows[0]["expires_at"])
}

fn timestamp(value: &str) -> i64 {
    Timestamp::parse_from_rfc3339(value)
        .unwrap_or_else(|error| panic!("invalid durable timestamp {value:?}: {error}"))
        .to_micros_since_unix_epoch()
}

fn health(shard: &Standalone, guid: u64) -> u32 {
    number(
        &shard.query_rows(&format!(
            "SELECT health FROM game_world_entity WHERE guid = {guid}"
        ))[0],
        "health",
    )
}

fn areas(shard: &Standalone) -> Vec<Row> {
    shard.query_rows(&format!(
        "SELECT id FROM game_ground_area WHERE caster_guid = {CHARACTER}"
    ))
}

fn pending_casts(shard: &Standalone) -> Vec<Row> {
    shard.query_rows(&format!(
        "SELECT scheduled_id, scheduled_at FROM game_pending_cast WHERE caster_guid = {CHARACTER}"
    ))
}

fn locked_schools(shard: &Standalone) -> Vec<u8> {
    shard
        .query_rows(&format!(
            "SELECT school FROM game_school_lockout WHERE caster_guid = {CHARACTER}"
        ))
        .iter()
        .map(|row| number(row, "school"))
        .collect()
}

fn prevention_aura(shard: &Standalone, id: u32, source: i32) {
    use lyracore_shared::spell::taxonomy::{A_FLAG, CAST_FLAG_ALWAYS_HIT};
    insert_spell(
        shard,
        id,
        &[
            ("duration_ms", &5000u32),
            (
                "cast_flags",
                &(CAST_FLAG_ALWAYS_HIT | CAST_FLAG_IGNORE_RESISTANCES),
            ),
        ],
        &[
            ("kind", &A_FLAG),
            ("target", &T_TARGET_ENEMY),
            ("p_1", &source),
        ],
    );
}

fn prevention_bits(shard: &Standalone, guid: u64) -> u32 {
    use lyracore_shared::constants::unit_flags::{PACIFIED, SILENCED};
    let rows = shard.query_rows(&format!(
        "SELECT unit_flags FROM game_world_entity WHERE guid = {guid}"
    ));
    number::<u32>(&rows[0], "unit_flags") & (SILENCED | PACIFIED)
}

fn refused_by_control(shard: &Standalone, caster: u64, spell: u32, target: u64, reason: &str) {
    let result = shard.call(
        "debug_begin_cast",
        &[&caster.to_string(), &spell.to_string(), &target.to_string()],
    );
    let error = String::from_utf8_lossy(&result.stderr);
    assert!(
        !result.status.success() && error.contains(reason),
        "expected {reason}, got {error}"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn silence_interrupts_a_priest_and_expires_without_a_school_lockout() {
    use lyracore_shared::constants::unit_flags::SILENCED;
    const SILENCE: u32 = 5_124_201;
    let (shard, wolf) = stage("priest-silence");
    shard.assert_sql("UPDATE game_character SET class = 5 WHERE guid = 1");
    prevention_aura(&shard, SILENCE, 27);
    begin_cast(&shard, UNPUSHED_CAST, wolf);
    cast_until(&shard, wolf, SILENCE, CHARACTER, || {
        prevention_bits(&shard, CHARACTER) == SILENCED
    });
    assert_eq!(prevention_bits(&shard, CHARACTER), SILENCED);
    assert!(pending_casts(&shard).is_empty());
    assert!(locked_schools(&shard).is_empty());
    refused_by_control(&shard, CHARACTER, SLOW_CAST, wolf, "Silenced");
    shard.assert_call(
        "debug_begin_cast",
        &["1", &BITE.to_string(), &wolf.to_string()],
    );
    for _ in 0..101 {
        shard.assert_call("debug_advance_virtual_clock", &["50000"]);
    }
    assert_eq!(prevention_bits(&shard, CHARACTER), 0);
    begin_cast(&shard, SLOW_CAST, wolf);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn pacify_and_silence_restrict_distinct_creature_spells_until_the_last_holder_ends() {
    use lyracore_shared::constants::unit_flags::{PACIFIED, SILENCED};
    const PACIFY: u32 = 5_124_202;
    const BOTH: u32 = 5_124_203;
    let (shard, wolf) = stage("creature-pacify");
    prevention_aura(&shard, PACIFY, 25);
    prevention_aura(&shard, BOTH, 60);
    cast_until(&shard, CHARACTER, PACIFY, wolf, || {
        prevention_bits(&shard, wolf) == PACIFIED
    });
    assert_eq!(prevention_bits(&shard, wolf), PACIFIED);
    refused_by_control(&shard, wolf, BITE, CHARACTER, "Pacified");
    shard.assert_call(
        "debug_begin_cast",
        &[&wolf.to_string(), &SLOW_CAST.to_string(), "1"],
    );
    let casting = || {
        !shard
            .query_rows(&format!(
                "SELECT spell_id FROM game_pending_cast WHERE caster_guid = {wolf}"
            ))
            .is_empty()
    };
    assert!(casting());
    cast_until(&shard, CHARACTER, BOTH, wolf, || {
        prevention_bits(&shard, wolf) == (PACIFIED | SILENCED)
    });
    assert_eq!(prevention_bits(&shard, wolf), PACIFIED | SILENCED);
    assert!(!casting());
    refused_by_control(&shard, wolf, SLOW_CAST, CHARACTER, "Silenced");
    shard.assert_call(
        "debug_shed_spell_auras",
        &[&wolf.to_string(), &BOTH.to_string()],
    );
    assert_eq!(prevention_bits(&shard, wolf), PACIFIED);
    shard.assert_call(
        "debug_shed_spell_auras",
        &[&wolf.to_string(), &PACIFY.to_string()],
    );
    assert_eq!(prevention_bits(&shard, wolf), 0);
    shard.assert_call(
        "debug_begin_cast",
        &[&wolf.to_string(), &BITE.to_string(), "1"],
    );

    // A same-partition login rebuild replaces the row without losing the
    // explicit target. An actual logout interrupts before the deadline.
    shard.assert_sql(&format!(
        "UPDATE game_spell SET first_unit_target = 6 WHERE spell_id = {SLOW_CAST}"
    ));
    shard.assert_call(
        "debug_begin_cast",
        &[&wolf.to_string(), &SLOW_CAST.to_string(), "1"],
    );
    let attempt = || {
        shard.query_rows(&format!(
            "SELECT scheduled_id FROM game_pending_cast WHERE caster_guid = {wolf}"
        ))
    };
    let before = attempt();
    assert_eq!(before.len(), 1);
    let key = serde_json::to_string(&vec![7u8; 40]).unwrap();
    shard.assert_call(
        "establish_session",
        &["1", &key, r#"{"__identity__":"0x1"}"#],
    );
    shard.assert_call("gw_player_login", &["1", &actor("1")]);
    assert_eq!(attempt(), before);
    shard.assert_call("debug_logout_character", &["1"]);
    assert!(!casting());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn silence_ends_only_channels_with_silence_prevention() {
    use lyracore_shared::constants::unit_flags::SILENCED;
    const SILENCE: u32 = 5_124_204;
    let (shard, wolf) = stage("silence-channel");
    prevention_aura(&shard, SILENCE, 27);
    for channel in [CHANNEL_AURA, UNSILENCEABLE_CHANNEL] {
        cast_until(&shard, CHARACTER, channel, wolf, || {
            !auras_of(&shard, channel).is_empty()
        });
        assert!(!auras_of(&shard, channel).is_empty());
        cast_until(&shard, wolf, SILENCE, CHARACTER, || {
            prevention_bits(&shard, CHARACTER) == SILENCED
        });
        assert_eq!(prevention_bits(&shard, CHARACTER), SILENCED);
        assert_eq!(
            auras_of(&shard, channel).is_empty(),
            channel == CHANNEL_AURA
        );
        assert!(locked_schools(&shard).is_empty());
        shard.assert_call("debug_shed_spell_auras", &["1", &SILENCE.to_string()]);
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn improved_counterspell_uses_the_first_rank_mask_even_against_an_idle_target() {
    use lyracore_shared::constants::unit_flags::SILENCED;
    use lyracore_shared::spell::taxonomy::{A_PROC_TRIGGER, CAST_FLAG_ALWAYS_HIT};
    let (shard, wolf) = stage("improved-counterspell");
    const FIRST: u32 = 5_124_210;
    const TALENT: u32 = 5_124_211;
    const SILENCE: u32 = 5_124_212;
    const INTERRUPT: u32 = 5_124_213;
    prevention_aura(&shard, SILENCE, 27);
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &TALENT),
            ("name", &"Improved Counterspell"),
            ("duration_ms", &600_000),
            ("gcd_ms", &0),
            ("family_name", &3),
            ("proc_flags", &87376),
            ("proc_chance", &100),
            ("equipped_item_class", &-1),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(TALENT, 0)),
            ("spell_id", &TALENT),
            ("kind", &A_PROC_TRIGGER),
            ("target", &T_SELF),
            ("trigger_spell", &SILENCE),
        ],
    );
    shard.insert_row(
        "game_spell_chain",
        &[
            ("spell_id", &TALENT),
            ("prev_spell", &FIRST),
            ("first_spell", &FIRST),
            ("rank", &2),
        ],
    );
    shard.insert_row(
        "game_spell_proc_event",
        &[
            ("spell_id", &FIRST),
            ("family_name", &3),
            ("family_flags", &16384),
        ],
    );
    shard.assert_call("debug_force_cast", &["1", &TALENT.to_string()]);
    // A proc holder is ineligible at its application timestamp.
    shard.assert_call("debug_advance_virtual_clock", &["50000"]);
    insert_spell(
        &shard,
        INTERRUPT,
        &[
            ("family_name", &3),
            ("family_flags", &1),
            ("damage_class", &1),
            (
                "cast_flags",
                &(CAST_FLAG_ALWAYS_HIT | CAST_FLAG_IGNORE_RESISTANCES),
            ),
        ],
        &[("kind", &E_INTERRUPT), ("target", &T_TARGET_ENEMY)],
    );
    let cast = || {
        shard.assert_call(
            "debug_begin_cast",
            &["1", &INTERRUPT.to_string(), &wolf.to_string()],
        )
    };
    cast();
    assert_eq!(prevention_bits(&shard, wolf), 0);
    shard.assert_sql(&format!(
        "UPDATE game_spell SET family_flags = 278528 WHERE spell_id = {INTERRUPT}"
    ));
    cast();
    assert_eq!(prevention_bits(&shard, wolf), SILENCED);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn channel_pushback_does_not_skip_a_pulse_due_on_the_same_update() {
    let (shard, wolf) = stage("channel-pushback-tie");
    cast_until(&shard, CHARACTER, CHANNEL_AURA, wolf, || {
        !channel_auras(&shard).is_empty()
    });
    let end = channel_end(&shard, CHANNEL_AURA);
    let now = end - i64::from(CHANNEL_DURATION_MS) * 1000;
    // Reproduce the instant after the swing wakes but before the channel wake runs.
    shard.assert_sql(&format!("UPDATE game_aura SET next_tick_micros = {now} WHERE caster_guid = {CHARACTER} AND spell_id = {CHANNEL_AURA}"));
    bite_until(&shard, wolf, || channel_end(&shard, CHANNEL_AURA) != end);
    assert_eq!(channel_end(&shard, CHANNEL_AURA), end - 1_000_000);
    let rows=shard.query_rows(&format!("SELECT next_tick_micros FROM game_aura WHERE caster_guid = {CHARACTER} AND spell_id = {CHANNEL_AURA}"));
    assert_eq!(number::<i64>(&rows[0], "next_tick_micros"), now);
}
