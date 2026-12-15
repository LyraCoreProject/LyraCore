mod support;

use lyracore_package_delta::fixture_ids::TEST_WOLF_ENTRY;
use lyracore_package_delta::packed_spell_effect_id;
use lyracore_shared::spell::taxonomy::{
    A_FLAG, A_INERT, A_STEALTH, CAST_FLAG_ALWAYS_HIT, CAST_FLAG_IGNORE_RESISTANCES, P_FLAG,
    SPELL_ATTR_PASSIVE, T_SELF, T_TARGET_ALLY, T_TARGET_ENEMY,
};
use support::{Field, Row, Standalone};

const CHARACTER: u64 = 1;
const STEALTH_LIKE: u32 = 5_160_001;
const INVISIBILITY_LIKE: u32 = 5_160_002;
const PASSIVE_INVISIBILITY: u32 = 5_160_003;
// A Hunter's Mark shape: a hostile Aura that deals no damage.
const HOSTILE_MARK: u32 = 5_160_004;
const HELPFUL_MARK: u32 = 5_160_005;
// vmangos SPELL_AURA_MOD_INVISIBILITY, kept in an `A_FLAG` effect's `p_1`.
const AURA_MOD_INVISIBILITY: i32 = 18;
// vmangos ALLOW_WHILE_STEALTHED in AttributesEx, ALLOW_WHILE_INVISIBLE and NOT_AN_ACTION in Ex2.
const ALLOW_WHILE_STEALTHED: u32 = 0x20;
const ALLOW_WHILE_INVISIBLE: u32 = 0x4000;
const NOT_AN_ACTION: u32 = 0x1000_0000;
const AURA_MS: u32 = 600_000;
const MARK_SPEED_YPS: f32 = 28.0;
const APART_YD: f32 = 15.0;
// 20 ticks of 50 ms pass the 535 ms flight over 15 yards at 28 yd/s.
const FLIGHT_TICKS: &str = "20";
const CHARACTER_FACTION: u32 = 9_201;
const WOLF_FACTION: u32 = 9_202;

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_hostile_spell_that_deals_no_damage_ends_the_stealth_of_the_unit_it_lands_on() {
    let (shard, wolf) = stage("spell-hit-stealth-ends");
    cast_on_self(&shard, CHARACTER, STEALTH_LIKE);

    cast(&shard, wolf, HOSTILE_MARK, CHARACTER);

    assert_eq!(auras(&shard, CHARACTER, HOSTILE_MARK).len(), 1);
    assert!(
        auras(&shard, CHARACTER, STEALTH_LIKE).is_empty(),
        "vmangos Spell::DoSpellHitOnUnit ends the stealth of a unit an unfriendly spell hits"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_spell_allowed_while_stealthed_or_not_an_action_leaves_its_unit_stealthed() {
    for (name, column, attribute) in [
        (
            "spell-hit-stealth-allowed",
            "attributes_ex",
            ALLOW_WHILE_STEALTHED,
        ),
        (
            "spell-hit-stealth-not-an-action",
            "attributes_ex_2",
            NOT_AN_ACTION,
        ),
    ] {
        let (shard, wolf) = stage(name);
        shard.assert_sql(&format!(
            "UPDATE game_spell SET {column} = {attribute} WHERE spell_id = {HOSTILE_MARK}"
        ));
        cast_on_self(&shard, CHARACTER, STEALTH_LIKE);

        cast(&shard, wolf, HOSTILE_MARK, CHARACTER);

        assert_eq!(auras(&shard, CHARACTER, HOSTILE_MARK).len(), 1);
        assert_eq!(
            auras(&shard, CHARACTER, STEALTH_LIKE).len(),
            1,
            "vmangos keeps the stealth for a spell whose {column} holds {attribute:#x}"
        );
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_hostile_spell_ends_invisibility_and_leaves_a_passive_invisibility() {
    let (shard, wolf) = stage("spell-hit-invisibility-ends");
    cast_on_self(&shard, CHARACTER, INVISIBILITY_LIKE);
    cast_on_self(&shard, CHARACTER, PASSIVE_INVISIBILITY);

    cast(&shard, wolf, HOSTILE_MARK, CHARACTER);

    assert!(
        auras(&shard, CHARACTER, INVISIBILITY_LIKE).is_empty(),
        "vmangos RemoveNonPassiveSpellsCausingAura(SPELL_AURA_MOD_INVISIBILITY)"
    );
    assert_eq!(auras(&shard, CHARACTER, PASSIVE_INVISIBILITY).len(), 1);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_spell_allowed_while_invisible_ends_stealth_and_leaves_invisibility() {
    let (shard, wolf) = stage("spell-hit-invisibility-allowed");
    shard.assert_sql(&format!(
        "UPDATE game_spell SET attributes_ex_2 = {ALLOW_WHILE_INVISIBLE} \
         WHERE spell_id = {HOSTILE_MARK}"
    ));
    // A cast that is not stealth safe ends its caster's stealth, so the invisibility goes first.
    cast_on_self(&shard, CHARACTER, INVISIBILITY_LIKE);
    cast_on_self(&shard, CHARACTER, STEALTH_LIKE);
    assert_eq!(auras(&shard, CHARACTER, INVISIBILITY_LIKE).len(), 1);

    cast(&shard, wolf, HOSTILE_MARK, CHARACTER);

    assert!(auras(&shard, CHARACTER, STEALTH_LIKE).is_empty());
    assert_eq!(
        auras(&shard, CHARACTER, INVISIBILITY_LIKE).len(),
        1,
        "vmangos SPELL_ATTR_EX2_ALLOW_WHILE_INVISIBLE keeps the invisibility"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_friendly_units_spell_leaves_a_stealthed_unit_stealthed() {
    let (shard, wolf) = stage("spell-hit-stealth-friendly");
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET faction_template = {CHARACTER_FACTION} WHERE guid = {wolf}"
    ));
    cast_on_self(&shard, CHARACTER, STEALTH_LIKE);

    cast(&shard, wolf, HELPFUL_MARK, CHARACTER);

    assert_eq!(auras(&shard, CHARACTER, HELPFUL_MARK).len(), 1);
    assert_eq!(
        auras(&shard, CHARACTER, STEALTH_LIKE).len(),
        1,
        "vmangos ends stealth only for a caster that is not friendly to the unit"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_travelling_spell_ends_stealth_when_it_lands_not_at_launch() {
    let (shard, wolf) = stage("spell-hit-stealth-travelling");
    shard.assert_sql(&format!(
        "UPDATE game_spell SET speed_yps = {MARK_SPEED_YPS} WHERE spell_id = {HOSTILE_MARK}"
    ));
    let wolf_row = shard
        .query_rows(&format!(
            "SELECT x, y FROM game_world_entity WHERE guid = {wolf}"
        ))
        .remove(0);
    let (wolf_x, wolf_y): (f32, f32) = (
        support::number(&wolf_row, "x"),
        support::number(&wolf_row, "y"),
    );
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET x = {}, y = {wolf_y}, orientation = {} \
         WHERE guid = {CHARACTER}",
        wolf_x + APART_YD,
        std::f32::consts::PI
    ));
    cast_on_self(&shard, wolf, STEALTH_LIKE);

    cast(&shard, CHARACTER, HOSTILE_MARK, wolf);
    assert_eq!(
        auras(&shard, wolf, STEALTH_LIKE).len(),
        1,
        "the wolf stays stealthed while the spell flies"
    );

    shard.assert_call("debug_advance_roll_batch", &[FLIGHT_TICKS]);
    assert_eq!(auras(&shard, wolf, HOSTILE_MARK).len(), 1);
    let wolf_x_after: f32 = support::number(
        &shard
            .query_rows(&format!(
                "SELECT x FROM game_world_entity WHERE guid = {wolf}"
            ))
            .remove(0),
        "x",
    );
    assert!(
        (wolf_x_after - wolf_x).abs() < 1.0,
        "the wolf stays 15 yd away, so no swing of its own ends its stealth"
    );
    assert!(
        auras(&shard, wolf, STEALTH_LIKE).is_empty(),
        "vmangos runs DoSpellHitOnUnit for a delayed spell when it reaches its unit"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_delayed_mark_evades_an_explicit_target_still_hidden_after_reveal() {
    let (shard, wolf) = stage("spell-hit-stealth-kept-at-impact");
    shard.assert_sql(&format!(
        "UPDATE game_spell SET speed_yps = {MARK_SPEED_YPS}, attributes_ex = {ALLOW_WHILE_STEALTHED} WHERE spell_id = {HOSTILE_MARK}"
    ));
    launch_mark(&shard, wolf, CHARACTER);
    cast_on_self(&shard, CHARACTER, STEALTH_LIKE);
    shard.assert_call("debug_advance_roll_batch", &[FLIGHT_TICKS]);
    assert_eq!(auras(&shard, CHARACTER, STEALTH_LIKE).len(), 1);
    assert!(auras(&shard, CHARACTER, HOSTILE_MARK).is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_delayed_hostile_mark_evades_a_target_that_became_friendly() {
    let (shard, wolf) = stage("spell-hit-friendly-at-impact");
    shard.assert_sql(&format!(
        "UPDATE game_spell SET speed_yps = {MARK_SPEED_YPS} WHERE spell_id = {HOSTILE_MARK}"
    ));
    launch_mark(&shard, CHARACTER, wolf);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET faction_template = {CHARACTER_FACTION} WHERE guid = {wolf}"
    ));
    shard.assert_call("debug_advance_roll_batch", &[FLIGHT_TICKS]);
    assert!(auras(&shard, wolf, HOSTILE_MARK).is_empty());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_delayed_mark_evades_passive_invisibility_above_the_casters_detection() {
    let (shard, wolf) = stage("spell-hit-passive-invisibility");
    shard.assert_sql(&format!(
        "UPDATE game_spell SET speed_yps = {MARK_SPEED_YPS} WHERE spell_id = {HOSTILE_MARK}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_spell_effect SET base_points = 10 WHERE spell_id = {PASSIVE_INVISIBILITY}"
    ));
    launch_mark(&shard, wolf, CHARACTER);
    cast_on_self(&shard, CHARACTER, PASSIVE_INVISIBILITY);
    shard.assert_call("debug_advance_roll_batch", &[FLIGHT_TICKS]);
    assert_eq!(auras(&shard, CHARACTER, PASSIVE_INVISIBILITY).len(), 1);
    assert!(auras(&shard, CHARACTER, HOSTILE_MARK).is_empty());
}

fn launch_mark(shard: &Standalone, caster: u64, target: u64) {
    cast(shard, caster, HOSTILE_MARK, target);
    assert_eq!(shard.query_rows(&format!(
        "SELECT scheduled_id FROM game_pending_spell_impact WHERE target_guid = {target} AND spell_id = {HOSTILE_MARK}"
    )).len(), 1);
}

fn stage(name: &str) -> (Standalone, u64) {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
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
        "UPDATE game_world_entity SET godmode = false, level = 60 WHERE guid = {CHARACTER}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET simulation_indexed = false, level = 60 WHERE guid = {wolf}"
    ));
    hostile_factions(&shard, wolf);
    insert_spells(&shard);
    (shard, wolf)
}

// The bare Standalone has no faction rows; these make the Character and the wolf enemies.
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

fn insert_spells(shard: &Standalone) {
    let helpful: Vec<Field> = vec![("is_negative", &false), ("duration_ms", &AURA_MS)];
    insert_spell(
        shard,
        STEALTH_LIKE,
        &helpful,
        &[("kind", &A_STEALTH), ("target", &T_SELF)],
    );
    let invisibility: Vec<Field> = vec![
        ("kind", &A_FLAG),
        ("target", &T_SELF),
        ("p_0_kind", &P_FLAG),
        ("p_1", &AURA_MOD_INVISIBILITY),
    ];
    insert_spell(shard, INVISIBILITY_LIKE, &helpful, &invisibility);
    insert_spell(
        shard,
        PASSIVE_INVISIBILITY,
        &[
            ("is_negative", &false),
            ("duration_ms", &AURA_MS),
            ("attributes", &SPELL_ATTR_PASSIVE),
        ],
        &invisibility,
    );
    insert_spell(
        shard,
        HOSTILE_MARK,
        &[("duration_ms", &AURA_MS)],
        &[("kind", &A_INERT), ("target", &T_TARGET_ENEMY)],
    );
    insert_spell(
        shard,
        HELPFUL_MARK,
        &helpful,
        &[("kind", &A_INERT), ("target", &T_TARGET_ALLY)],
    );
}

// A zero range skips the range check, and without a speed a direct hit lands in its cast.
fn insert_spell(shard: &Standalone, spell_id: u32, spell: &[Field], effect: &[Field]) {
    let name = format!("Spell hit stealth fixture {spell_id}");
    let mut spell_row: Vec<Field> = vec![
        ("spell_id", &spell_id),
        ("name", &name),
        ("school_mask", &1u8),
        ("range_yd", &0),
        ("is_negative", &true),
        ("gcd_ms", &0),
        ("cooldown_ms", &0),
        (
            "cast_flags",
            &(CAST_FLAG_ALWAYS_HIT | CAST_FLAG_IGNORE_RESISTANCES),
        ),
    ];
    spell_row.retain(|(column, _)| !spell.iter().any(|(given, _)| given == column));
    spell_row.extend_from_slice(spell);
    shard.insert_row("game_spell", &spell_row);
    let effect_id = packed_spell_effect_id(spell_id, 0);
    let mut effect_row: Vec<Field> = vec![("id", &effect_id), ("spell_id", &spell_id)];
    effect_row.extend_from_slice(effect);
    shard.insert_row("game_spell_effect", &effect_row);
}

fn cast_on_self(shard: &Standalone, unit: u64, spell_id: u32) {
    cast(shard, unit, spell_id, unit);
    assert_eq!(auras(shard, unit, spell_id).len(), 1, "{spell_id} lands");
}

fn cast(shard: &Standalone, caster: u64, spell_id: u32, target: u64) {
    shard.assert_call(
        "debug_force_cast_at",
        &[
            &caster.to_string(),
            &spell_id.to_string(),
            &target.to_string(),
        ],
    );
}

fn auras(shard: &Standalone, unit: u64, spell_id: u32) -> Vec<Row> {
    shard.query_rows(&format!(
        "SELECT id FROM game_aura WHERE target_guid = {unit} AND spell_id = {spell_id}"
    ))
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn stealth_interrupts_a_preparing_enemy_unless_that_enemy_has_marked_the_rogue() {
    for (name, marked) in [("stealth-interrupt", false), ("stealth-marked", true)] {
        let (shard, wolf) = stage(name);
        if marked {
            insert_spell(
                &shard,
                1130,
                &[("duration_ms", &AURA_MS)],
                &[("kind", &A_FLAG), ("target", &T_TARGET_ENEMY), ("p_1", &68)],
            );
            cast(&shard, wolf, 1130, CHARACTER);
        }
        shard.assert_sql(&format!(
            "UPDATE game_spell SET cast_time_ms = 3000 WHERE spell_id = {HOSTILE_MARK}"
        ));
        shard.assert_call(
            "debug_begin_cast",
            &[
                &wolf.to_string(),
                &HOSTILE_MARK.to_string(),
                &CHARACTER.to_string(),
            ],
        );
        shard.assert_call("debug_advance_virtual_clock", &["50000"]);
        let pending = || {
            shard.query_rows(&format!(
                "SELECT spell_id FROM game_pending_cast WHERE caster_guid = {wolf}"
            ))
        };
        assert_eq!(pending().len(), 1);
        cast_on_self(&shard, CHARACTER, STEALTH_LIKE);
        assert_eq!(pending().len(), usize::from(marked));
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn prowl_qualifies_for_a_stealth_opener_and_ends_when_it_hits() {
    let (shard, wolf) = stage("prowl-opener");
    const PROWL: u32 = 5215;
    insert_spell(
        &shard,
        PROWL,
        &[
            ("is_negative", &false),
            ("duration_ms", &AURA_MS),
            // Prowl's World mask 0x3c07 includes ACTION_CANCELS, bit 8 after import.
            ("aura_interrupt", &0xc781u16),
            ("dispel_type", &5u8),
        ],
        &[("kind", &A_FLAG), ("target", &T_SELF), ("p_1", &16)],
    );
    shard.assert_sql(&format!(
        "UPDATE game_spell SET attributes = 131072 WHERE spell_id = {HOSTILE_MARK}"
    ));
    cast_on_self(&shard, CHARACTER, PROWL);
    shard.assert_call(
        "debug_begin_cast",
        &[
            &CHARACTER.to_string(),
            &HOSTILE_MARK.to_string(),
            &wolf.to_string(),
        ],
    );
    assert_eq!(auras(&shard, wolf, HOSTILE_MARK).len(), 1);
    assert!(auras(&shard, CHARACTER, PROWL).is_empty());
}
