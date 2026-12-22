mod support;

use lyracore_package_delta::fixture_ids::{FIXTURE_BLADE, TEST_WOLF_ENTRY};
use lyracore_package_delta::packed_spell_effect_id;
use lyracore_shared::constants::{player_flags, unit_flags};
use lyracore_shared::form::OWN_POOL;
use lyracore_shared::spell::taxonomy::{
    A_FLAG, A_MOD_SPEED, A_PERIODIC_DAMAGE, A_SHAPESHIFT, CAST_FLAG_IGNORE_RESISTANCES, E_DAMAGE,
    P_FORM, SPELL_ATTR_PASSIVE, T_GROUND_AREA_AT_CASTER, T_SELF, T_TARGET_ENEMY,
};
use support::{fall, number, Field, Standalone};

const CHARACTER: u64 = 1;
const CHARACTER_HEALTH: u32 = 100;
const LETHAL_DAMAGE: u32 = 1_000;
const FIRE: u32 = 0x04;
const DIRECT_FIXTURE: u32 = 5_123_301;
const PERIODIC_FIXTURE: u32 = 5_123_302;
const GROUND_AREA_FIXTURE: u32 = 5_123_303;
const STRIKE_AND_SLOW_FIXTURE: u32 = 5_123_304;
const SAFE_FALL_FIXTURE: u32 = 5_123_305;
const SLOW_FALL_FIXTURE: u32 = 5_123_306;
// Spirit of Redemption.
const SPIRIT_FORM: u32 = 27827;
// Spell.dbc EffectApplyAuraName 105 SPELL_AURA_FEATHER_FALL and 144 SPELL_AURA_SAFE_FALL.
const AURA_FEATHER_FALL: i32 = 105;
const AURA_SAFE_FALL: i32 = 144;
// Safe Fall 1860's amount.
const SAFE_FALL_YD: i32 = 17;
const PERIOD_MS: u32 = 1_000;
// 50 ms scheduler ticks that pass three periods.
const THREE_PERIOD_TICKS: &str = "61";
// A cast at an equal level target misses at most 4% of the time.
const CAST_ATTEMPTS: usize = 20;
const CHARACTER_FACTION: u32 = 9_201;
const WOLF_FACTION: u32 = 9_202;
const DUEL: u64 = 509_0002;
// `state::ACTIVE` in `module/src/duel.rs`.
const ACTIVE: u8 = 2;
const MAIN_HAND_SLOT: u8 = 15;
const BLADE_DURABILITY: u32 = 100;
// A 21.7 yd fall costs 14 of 100 health.
const FALL_DAMAGE: u32 = 14;

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_creature_spell_kills_a_character_with_the_death_durability_loss() {
    let (shard, wolf) = stage("creature-spell-kills-character");
    equip_blade(&shard);
    insert_direct_spell(&shard);

    cast_until(&shard, wolf, DIRECT_FIXTURE, CHARACTER, || {
        is_dead(&shard, CHARACTER)
    });

    assert_killed(&shard, CHARACTER);
    assert_eq!(
        blade_durability(&shard),
        BLADE_DURABILITY * 9 / 10,
        "a death to a creature costs ten percent of the maximum"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_spell_kill_by_a_characters_pet_costs_no_durability() {
    let (shard, wolf) = stage("pet-spell-kills-character");
    let owner = spawn_rival(&shard);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET owner_guid = {owner} WHERE guid = {wolf}"
    ));
    let flags = &shard.query_rows(&format!(
        "SELECT unit_flags, player_flags FROM game_world_entity WHERE guid = {CHARACTER}"
    ))[0];
    let unit: u32 = flags["unit_flags"].parse().unwrap();
    let player: u32 = flags["player_flags"].parse().unwrap();
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET unit_flags = {}, player_flags = {} WHERE guid = {CHARACTER}",
        unit | unit_flags::PVP,
        player | player_flags::PVP_DESIRED
    ));
    equip_blade(&shard);
    insert_direct_spell(&shard);

    cast_until(&shard, wolf, DIRECT_FIXTURE, CHARACTER, || {
        is_dead(&shard, CHARACTER)
    });

    assert_killed(&shard, CHARACTER);
    assert_eq!(
        blade_durability(&shard),
        BLADE_DURABILITY,
        "vmangos Unit::Kill spares the loss when a Character controls the killer"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_debuff_after_a_lethal_hit_in_the_same_cast_stays_off_the_corpse() {
    let (shard, wolf) = stage("lethal-cast-debuff-skips-corpse");
    insert_spell(
        &shard,
        STRIKE_AND_SLOW_FIXTURE,
        &[("duration_ms", &10_000)],
        &[("kind", &E_DAMAGE), ("base_points", &LETHAL_DAMAGE)],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(STRIKE_AND_SLOW_FIXTURE, 1)),
            ("spell_id", &STRIKE_AND_SLOW_FIXTURE),
            ("effect_index", &1),
            ("kind", &A_MOD_SPEED),
            ("base_points", &-50),
            ("target", &T_TARGET_ENEMY),
        ],
    );

    cast_until(&shard, wolf, STRIKE_AND_SLOW_FIXTURE, CHARACTER, || {
        is_dead(&shard, CHARACTER)
    });

    assert_killed(&shard, CHARACTER);
    assert!(shard
        .query_rows(&format!(
            "SELECT id FROM game_aura WHERE target_guid = {CHARACTER} \
             AND spell_id = {STRIKE_AND_SLOW_FIXTURE}"
        ))
        .is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_periodic_damage_tick_kills_a_character() {
    let (shard, wolf) = stage("periodic-tick-kills-character");
    apply_lethal_periodic_damage(&shard, wolf);

    shard.assert_call("debug_advance_roll_batch", &[THREE_PERIOD_TICKS]);

    assert_killed(&shard, CHARACTER);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_periodic_damage_tick_from_a_dead_caster_still_kills_a_character() {
    let (shard, wolf) = stage("periodic-tick-dead-caster-kills-character");
    apply_lethal_periodic_damage(&shard, wolf);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET dead = true WHERE guid = {wolf}"
    ));

    shard.assert_call("debug_advance_roll_batch", &[THREE_PERIOD_TICKS]);

    assert_killed(&shard, CHARACTER);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_periodic_damage_tick_from_a_gone_caster_leaves_the_character_alive() {
    let (shard, wolf) = stage("periodic-tick-gone-caster-spares-character");
    apply_lethal_periodic_damage(&shard, wolf);
    shard.assert_sql(&format!(
        "DELETE FROM game_world_entity WHERE guid = {wolf}"
    ));

    shard.assert_call("debug_advance_roll_batch", &[THREE_PERIOD_TICKS]);

    assert_eq!(health(&shard, CHARACTER), CHARACTER_HEALTH);
    assert!(!is_dead(&shard, CHARACTER));
    assert_eq!(
        periodic_aura_ids(&shard).len(),
        1,
        "the effect idles until it expires"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_ground_area_tick_kills_a_character() {
    let (shard, wolf) = stage("ground-area-kills-character");
    insert_spell(
        &shard,
        GROUND_AREA_FIXTURE,
        &[("duration_ms", &10_000)],
        &[
            ("kind", &A_PERIODIC_DAMAGE),
            ("target", &T_GROUND_AREA_AT_CASTER),
            ("base_points", &LETHAL_DAMAGE),
            ("period_ms", &PERIOD_MS),
            ("radius_yd", &10.0),
        ],
    );
    shard.assert_call(
        "debug_spawn_ground_area",
        &[&wolf.to_string(), &GROUND_AREA_FIXTURE.to_string()],
    );

    shard.assert_call("debug_advance_roll_batch", &[THREE_PERIOD_TICKS]);

    assert_killed(&shard, CHARACTER);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_lethal_spell_from_a_duel_opponent_ends_the_duel_at_one_health() {
    let (shard, _) = stage("duel-spell-ends-at-one-health");
    let rival = spawn_rival(&shard);
    start_duel(&shard, rival);
    insert_direct_spell(&shard);

    cast_until(&shard, rival, DIRECT_FIXTURE, CHARACTER, || {
        duel_ended(&shard)
    });

    assert_duel_loser_at_one_health(&shard);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_lethal_spell_from_a_duel_opponents_pet_ends_the_duel_at_one_health() {
    let (shard, wolf) = stage("duel-pet-spell-ends-at-one-health");
    let rival = spawn_rival(&shard);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET owner_guid = {rival} WHERE guid = {wolf}"
    ));
    start_duel(&shard, rival);
    insert_direct_spell(&shard);

    cast_until(&shard, wolf, DIRECT_FIXTURE, CHARACTER, || {
        duel_ended(&shard)
    });

    assert_duel_loser_at_one_health(&shard);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_fall_that_leaves_a_duelist_at_one_health_ends_the_duel() {
    let (shard, _) = stage("duel-fall-ends-at-one-health");
    let rival = spawn_rival(&shard);
    start_duel(&shard, rival);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET health = {} WHERE guid = {CHARACTER}",
        FALL_DAMAGE + 1
    ));

    fall(&shard, CHARACTER, 21.7, 1_500, 10);

    assert!(duel_ended(&shard), "the fall must end the Duel");
    assert_duel_loser_at_one_health(&shard);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn safe_fall_takes_its_yards_off_the_height_of_a_fall() {
    let (shard, _) = stage("safe-fall");
    learn_flag_passive(&shard, SAFE_FALL_FIXTURE, AURA_SAFE_FALL, SAFE_FALL_YD);

    // 21.7 yd, 4.7 yd past Safe Fall, takes nothing.
    fall(&shard, CHARACTER, 21.7, 1_500, 10);
    assert_eq!(health(&shard, CHARACTER), CHARACTER_HEALTH);

    // 38.6 yd takes what 21.6 yd would: 14 of 100 health, not 45.
    fall(&shard, CHARACTER, 38.6, 2_000, 20);
    assert_eq!(health(&shard, CHARACTER), CHARACTER_HEALTH - 14);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_slow_falling_character_takes_no_fall_damage() {
    let (shard, _) = stage("slow-fall");
    learn_flag_passive(&shard, SLOW_FALL_FIXTURE, AURA_FEATHER_FALL, 0);

    // The height alone would kill the Character.
    fall(&shard, CHARACTER, 100.0, 10_000, 10);

    assert_eq!(health(&shard, CHARACTER), CHARACTER_HEALTH);
}

/// A Priest that the wolf has killed, and whose spirit form still stands.
fn priest_in_spirit_form(name: &str) -> Standalone {
    const PASSIVE: u32 = 20711;
    const FORM: u32 = 32;
    const AURA_DUMMY: i32 = 4;
    let (shard, wolf) = stage(name);
    let bytes: u32 = number(
        &shard
            .query_rows(&format!(
                "SELECT unit_bytes_0 FROM game_world_entity WHERE guid = {CHARACTER}"
            ))
            .remove(0),
        "unit_bytes_0",
    );
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET unit_bytes_0 = {} WHERE guid = {CHARACTER}",
        bytes & !0xff00 | 5 << 8
    ));
    shard.insert_row(
        "game_form",
        &[
            ("form_id", &FORM),
            ("name", &"Spirit of Redemption"),
            ("spell_id", &SPIRIT_FORM),
            ("power_type", &OWN_POOL),
            ("client_form", &FORM),
        ],
    );
    insert_spell(
        &shard,
        SPIRIT_FORM,
        &[("duration_ms", &10_000)],
        &[
            ("kind", &A_SHAPESHIFT),
            ("target", &T_SELF),
            ("p_0", &FORM),
            ("p_0_kind", &P_FORM),
        ],
    );
    learn_flag_passive(&shard, PASSIVE, AURA_DUMMY, 0);
    equip_blade(&shard);

    insert_direct_spell(&shard);
    cast_until(&shard, wolf, DIRECT_FIXTURE, CHARACTER, || {
        has_death(&shard)
    });
    assert!(!is_dead(&shard, CHARACTER), "the spirit form still stands");
    shard
}

fn has_death(shard: &Standalone) -> bool {
    !shard
        .query_rows(&format!(
            "SELECT character_guid FROM game_character_death WHERE character_guid = {CHARACTER}"
        ))
        .is_empty()
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_priests_death_is_settled_at_the_blow_and_only_the_body_waits() {
    let shard = priest_in_spirit_form("spirit-form-death");
    assert_eq!(blade_durability(&shard), BLADE_DURABILITY * 9 / 10);
    let timers = || {
        let release = shard.query_rows(&format!(
            "SELECT release_at FROM game_character_death WHERE character_guid = {CHARACTER}"
        ));
        let streak = shard.query_rows(&format!(
            "SELECT death_expire_micros FROM game_character WHERE guid = {CHARACTER}"
        ));
        (
            release[0]["release_at"].clone(),
            number::<i64>(&streak[0], "death_expire_micros"),
        )
    };
    let settled = timers();
    assert!(settled.1 > 1_800_000_000_000_000);

    shard.assert_call(
        "debug_shed_spell_auras",
        &[&CHARACTER.to_string(), &SPIRIT_FORM.to_string()],
    );
    shard.assert_call("debug_advance_roll_batch", &["20"]);

    assert_killed(&shard, CHARACTER);
    assert!(has_death(&shard));
    assert_eq!(
        blade_durability(&shard),
        BLADE_DURABILITY * 9 / 10,
        "the end of the form costs nothing more"
    );
    assert_eq!(timers(), settled);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_restart_ends_the_spirit_form_and_leaves_the_priest_dead() {
    let shard = priest_in_spirit_form("spirit-form-restart");
    shard.assert_sql(&format!(
        "UPDATE game_character SET online = true WHERE guid = {CHARACTER}"
    ));

    shard.assert_sql("DELETE FROM game_creature_tick_cursor");
    shard.assert_call("debug_start_shard", &[]);
    shard.assert_call("debug_restore_sessionless_body", &[&CHARACTER.to_string()]);

    assert!(is_dead(&shard, CHARACTER));
    assert!(has_death(&shard));
    assert!(
        shard
            .query_rows(&format!(
                "SELECT id FROM game_aura WHERE target_guid = {CHARACTER} AND spell_id = {SPIRIT_FORM}"
            ))
            .is_empty(),
        "nothing is left to stand the body up"
    );
}

/// Teaches a passive whose one effect is the flag aura `aura`, and restores the Character's health.
fn learn_flag_passive(shard: &Standalone, spell_id: u32, aura: i32, amount: i32) {
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &spell_id),
            ("name", &format!("Fall fixture {spell_id}")),
            ("attributes", &SPELL_ATTR_PASSIVE),
            ("duration_ms", &0),
            ("gcd_ms", &0),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(spell_id, 0)),
            ("spell_id", &spell_id),
            ("kind", &A_FLAG),
            ("base_points", &amount),
            ("target", &T_SELF),
            ("p_1", &aura),
        ],
    );
    shard.assert_call(
        "debug_learn_spell",
        &[&CHARACTER.to_string(), &spell_id.to_string()],
    );
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET health = {CHARACTER_HEALTH}, \
         max_health = {CHARACTER_HEALTH} WHERE guid = {CHARACTER}"
    ));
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
        "UPDATE game_world_entity SET simulation_indexed = false, level = 60 WHERE guid = {wolf}"
    ));
    hostile_factions(&shard, wolf);
    (shard, wolf)
}

/// A second level 60 Character one yard from the first, in the first Character's faction.
fn spawn_rival(shard: &Standalone) -> u64 {
    shard.assert_call(
        "debug_create_package_character",
        &[r#""duel-test""#, r#""Rival""#, "1", "1"],
    );
    let rival: u64 = number(
        &shard
            .query_rows("SELECT guid FROM game_character WHERE name = 'Rival'")
            .remove(0),
        "guid",
    );
    shard.assert_call("debug_spawn_player_entity", &[&rival.to_string()]);
    let at = shard
        .query_rows(&format!(
            "SELECT x, y, z FROM game_world_entity WHERE guid = {CHARACTER}"
        ))
        .remove(0);
    let (x, y, z): (f32, f32, f32) = (number(&at, "x"), number(&at, "y"), number(&at, "z"));
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET simulation_indexed = false, x = {}, y = {y}, z = {z}, \
         level = 60, faction_template = {CHARACTER_FACTION} WHERE guid = {rival}",
        x + 1.0
    ));
    rival
}

fn start_duel(shard: &Standalone, rival: u64) {
    let at = shard
        .query_rows(&format!(
            "SELECT map_id, instance_id, x, y, z FROM game_world_entity WHERE guid = {CHARACTER}"
        ))
        .remove(0);
    shard.insert_row(
        "game_duel",
        &[
            ("id", &DUEL),
            ("flag_entry", &21680),
            ("initiator_guid", &rival),
            ("challenged_guid", &CHARACTER),
            ("map_id", &at["map_id"]),
            ("instance_id", &at["instance_id"]),
            ("flag_x", &at["x"]),
            ("flag_y", &at["y"]),
            ("flag_z", &at["z"]),
            ("state", &ACTIVE),
        ],
    );
}

// An enemy area effect picks only hostile units, and the bare Standalone has no faction rows.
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

fn equip_blade(shard: &Standalone) {
    shard.assert_sql(&format!(
        "UPDATE game_item_template SET max_durability = {BLADE_DURABILITY} \
         WHERE entry = {FIXTURE_BLADE}"
    ));
    shard.assert_call(
        "debug_equip_weapon",
        &[&CHARACTER.to_string(), &FIXTURE_BLADE.to_string()],
    );
    assert_eq!(blade_durability(shard), BLADE_DURABILITY);
}

fn blade_durability(shard: &Standalone) -> u32 {
    number(
        &shard
            .query_rows(&format!(
                "SELECT durability FROM game_item_instance \
                 WHERE owner_guid = {CHARACTER} AND slot = {MAIN_HAND_SLOT}"
            ))
            .remove(0),
        "durability",
    )
}

fn insert_direct_spell(shard: &Standalone) {
    insert_spell(
        shard,
        DIRECT_FIXTURE,
        &[],
        &[("kind", &E_DAMAGE), ("base_points", &LETHAL_DAMAGE)],
    );
}

// A zero range skips the range check, and without a speed a direct hit lands in its cast.
fn insert_spell(shard: &Standalone, spell_id: u32, spell: &[Field], effect: &[Field]) {
    let name = format!("Character damage death fixture {spell_id}");
    let mut spell_row: Vec<Field> = vec![
        ("spell_id", &spell_id),
        ("name", &name),
        ("school_mask", &FIRE),
        ("range_yd", &0),
        ("is_negative", &true),
        ("gcd_ms", &0),
        ("cooldown_ms", &0),
        ("cast_flags", &CAST_FLAG_IGNORE_RESISTANCES),
    ];
    spell_row.extend_from_slice(spell);
    shard.insert_row("game_spell", &spell_row);
    let effect_id = packed_spell_effect_id(spell_id, 0);
    let mut effect_row: Vec<Field> = vec![
        ("id", &effect_id),
        ("spell_id", &spell_id),
        ("target", &T_TARGET_ENEMY),
    ];
    effect_row.retain(|(column, _)| !effect.iter().any(|(given, _)| given == column));
    effect_row.extend_from_slice(effect);
    shard.insert_row("game_spell_effect", &effect_row);
}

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
    panic!("spell {spell_id} from {caster} did not land on {target} in {CAST_ATTEMPTS} casts");
}

fn apply_lethal_periodic_damage(shard: &Standalone, wolf: u64) {
    insert_spell(
        shard,
        PERIODIC_FIXTURE,
        &[("duration_ms", &30_000)],
        &[
            ("kind", &A_PERIODIC_DAMAGE),
            ("base_points", &LETHAL_DAMAGE),
            ("period_ms", &PERIOD_MS),
        ],
    );
    cast_until(shard, wolf, PERIODIC_FIXTURE, CHARACTER, || {
        !periodic_aura_ids(shard).is_empty()
    });
    assert_eq!(health(shard, CHARACTER), CHARACTER_HEALTH);
}

fn periodic_aura_ids(shard: &Standalone) -> Vec<support::Row> {
    shard.query_rows(&format!(
        "SELECT id FROM game_aura WHERE target_guid = {CHARACTER} \
         AND spell_id = {PERIODIC_FIXTURE}"
    ))
}

fn duel_ended(shard: &Standalone) -> bool {
    shard
        .query_rows(&format!("SELECT id FROM game_duel WHERE id = {DUEL}"))
        .is_empty()
}

fn assert_duel_loser_at_one_health(shard: &Standalone) {
    let loser = shard
        .query_rows(&format!(
            "SELECT health, dead FROM game_world_entity WHERE guid = {CHARACTER}"
        ))
        .remove(0);
    assert_eq!(loser["dead"], "false", "the Duel loser must survive");
    assert_eq!(loser["health"], "1");
}

fn assert_killed(shard: &Standalone, guid: u64) {
    let row = shard
        .query_rows(&format!(
            "SELECT health, dead FROM game_world_entity WHERE guid = {guid}"
        ))
        .remove(0);
    assert_eq!(row["dead"], "true", "the Character must die: {row:?}");
    assert_eq!(row["health"], "0");
}

fn is_dead(shard: &Standalone, guid: u64) -> bool {
    shard.query_rows(&format!(
        "SELECT dead FROM game_world_entity WHERE guid = {guid}"
    ))[0]["dead"]
        == "true"
}

fn health(shard: &Standalone, guid: u64) -> u32 {
    number(
        &shard
            .query_rows(&format!(
                "SELECT health FROM game_world_entity WHERE guid = {guid}"
            ))
            .remove(0),
        "health",
    )
}
