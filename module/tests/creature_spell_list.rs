mod support;

use lyracore_package_delta::fixture_ids::TEST_WOLF_ENTRY;
use lyracore_package_delta::packed_spell_effect_id;
use lyracore_shared::creature_spell_list::cast_flag;
use lyracore_shared::spell::taxonomy::{A_MOD_HEALTH_REGEN_PCT, T_SELF, T_TARGET_ANY};
use support::{distance, number, position, Standalone};

const LIST: u32 = 510_000;
const FIRST_SPELL: u32 = 5_153_201;
const SECOND_SPELL: u32 = 5_153_202;
const FRIENDS: u32 = 9_101;
// vmangos `ScriptTarget`.
const TARGET_CASTER: u8 = 0;
const TARGET_VICTIM: u8 = 1;
const TARGET_INJURED_FRIEND_EXCEPT_CASTER: u8 = 18;
const SCHEDULER_WINDOW_MS: u32 = 50;
const NEVER_AGAIN_MS: u32 = 3_600_000;

struct Slot {
    slot: u8,
    spell: u32,
    probability: u8,
    cast_target: u8,
    cast_flags: u16,
    initial_ms: (u32, u32),
    repeat_ms: (u32, u32),
}

impl Slot {
    fn at_once(slot: u8, spell: u32, cast_target: u8) -> Self {
        Self {
            slot,
            spell,
            probability: 100,
            cast_target,
            cast_flags: 0,
            initial_ms: (0, 0),
            repeat_ms: (NEVER_AGAIN_MS, NEVER_AGAIN_MS),
        }
    }
}

fn stage(name: &str) -> Standalone {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    shard.assert_sql("UPDATE game_world_entity SET godmode = true WHERE guid = 1");
    shard
}

fn give_wolves_the_list(shard: &Standalone, slots: &[Slot]) {
    shard.insert_row(
        "game_creature_spell_list",
        &[("creature_entry", &TEST_WOLF_ENTRY), ("list_id", &LIST)],
    );
    for slot in slots {
        shard.insert_row(
            "game_creature_spell_list_slot",
            &[
                ("id", &(u64::from(LIST) * 8 + u64::from(slot.slot) - 1)),
                ("list_id", &LIST),
                ("slot", &slot.slot),
                ("spell_id", &slot.spell),
                ("probability", &slot.probability),
                ("cast_target", &slot.cast_target),
                ("cast_flags", &slot.cast_flags),
                ("initial_min_ms", &slot.initial_ms.0),
                ("initial_max_ms", &slot.initial_ms.1),
                ("repeat_min_ms", &slot.repeat_ms.0),
                ("repeat_max_ms", &slot.repeat_ms.1),
            ],
        );
    }
}

/// An instant spell that leaves a ten-minute Aura on `effect_target`.
fn aura_spell(shard: &Standalone, spell_id: u32, effect_target: u8, range_yd: u32) {
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &spell_id),
            ("name", &"Spell list fixture"),
            ("duration_ms", &600_000),
            ("gcd_ms", &0),
            ("range_yd", &range_yd),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(spell_id, 0)),
            ("spell_id", &spell_id),
            ("effect_index", &0),
            ("kind", &A_MOD_HEALTH_REGEN_PCT),
            ("target", &effect_target),
        ],
    );
}

fn wolf(shard: &Standalone, offset_yd: f32) -> String {
    shard.assert_call(
        "debug_spawn_at_feet",
        &["1", &TEST_WOLF_ENTRY.to_string(), &offset_yd.to_string()],
    );
    let guid = shard
        .query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY}"
        ))
        .into_iter()
        .map(|row| row["guid"].parse::<u64>().unwrap())
        .max()
        .unwrap()
        .to_string();
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET simulation_indexed = true, health = 1000, \
         max_health = 1000 WHERE guid = {guid}"
    ));
    guid
}

/// The Character's hit lands one scheduler window later and the creature takes it as its victim.
fn pull(shard: &Standalone, creature: &str) {
    shard.assert_call(
        "debug_stage_virtual_spell_impact",
        &["1", creature, "10", "50000"],
    );
    advance_ms(shard, SCHEDULER_WINDOW_MS);
    assert_eq!(
        shard
            .query_rows(&format!(
                "SELECT target_guid FROM game_melee_attack WHERE attacker_guid = {creature}"
            ))
            .first()
            .map(|row| row["target_guid"].as_str()),
        Some("1"),
        "the creature fights the Character that hit it"
    );
}

fn advance_ms(shard: &Standalone, ms: u32) {
    assert_eq!(ms % SCHEDULER_WINDOW_MS, 0, "{ms} ms");
    shard.assert_call(
        "debug_advance_roll_batch",
        &[&(ms / SCHEDULER_WINDOW_MS).to_string()],
    );
}

/// The casters of each `spell` Aura on `unit`.
fn aura_casters(shard: &Standalone, unit: &str, spell: u32) -> Vec<String> {
    let spell = spell.to_string();
    shard
        .query_rows(&format!(
            "SELECT spell_id, caster_guid FROM game_aura WHERE target_guid = {unit}"
        ))
        .into_iter()
        .filter(|row| row["spell_id"] == spell)
        .map(|row| row["caster_guid"].clone())
        .collect()
}

fn has_aura(shard: &Standalone, unit: &str, spell: u32) -> bool {
    !aura_casters(shard, unit, spell).is_empty()
}

fn yards_from_character(shard: &Standalone, creature: &str) -> f32 {
    let at = |guid: &str| {
        position(
            &shard.query_rows(&format!(
                "SELECT x, y, z FROM game_world_entity WHERE guid = {guid}"
            ))[0],
        )
    };
    distance(at(creature), at("1"))
}

fn list_states(shard: &Standalone, creature: &str) -> Vec<support::Row> {
    shard.query_rows(&format!(
        "SELECT holds_position, next_pass_ms FROM game_creature_spell_list_state \
         WHERE creature_guid = {creature}"
    ))
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_slots_first_cast_comes_between_its_first_delay_less_one_pass_and_its_longest_delay() {
    let shard = stage("spell-list-first-delay");
    aura_spell(&shard, FIRST_SPELL, T_SELF, 0);
    give_wolves_the_list(
        &shard,
        &[Slot {
            initial_ms: (4_000, 6_000),
            ..Slot::at_once(1, FIRST_SPELL, TARGET_CASTER)
        }],
    );
    let creature = wolf(&shard, 2.0);
    pull(&shard, &creature);

    // vmangos casts at the first 1.2 s pass within 1.2 s of the rolled delay: 3.6 to 4.8 s here.
    advance_ms(&shard, 3_550);
    assert!(
        !has_aura(&shard, &creature, FIRST_SPELL),
        "no pass before 3.6 s may cast a slot whose first delay is at least 4 s"
    );
    advance_ms(&shard, 2_400);
    assert!(
        has_aura(&shard, &creature, FIRST_SPELL),
        "the slot casts by its longest first delay of 6 s"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_slot_stored_with_probability_zero_casts_on_its_first_pass() {
    let shard = stage("spell-list-probability-zero");
    aura_spell(&shard, FIRST_SPELL, T_SELF, 0);
    give_wolves_the_list(
        &shard,
        &[Slot {
            probability: 0,
            ..Slot::at_once(1, FIRST_SPELL, TARGET_CASTER)
        }],
    );
    let creature = wolf(&shard, 2.0);
    pull(&shard, &creature);

    advance_ms(&shard, 600);

    assert!(
        has_aura(&shard, &creature, FIRST_SPELL),
        "vmangos rolls only a non-zero chance, and loads a stored 0 as 100"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_injured_friend_slot_casts_on_the_hurt_ally_and_not_on_the_caster() {
    let shard = stage("spell-list-injured-friend");
    aura_spell(&shard, FIRST_SPELL, T_TARGET_ANY, 30);
    give_wolves_the_list(
        &shard,
        &[Slot::at_once(
            1,
            FIRST_SPELL,
            TARGET_INJURED_FRIEND_EXCEPT_CASTER,
        )],
    );
    shard.insert_row(
        "game_faction_template",
        &[
            ("id", &FRIENDS),
            ("faction", &FRIENDS),
            ("faction_group", &1),
            ("friend_group", &1),
        ],
    );
    let healthy = wolf(&shard, 2.0);
    let hurt = wolf(&shard, 4.0);
    for creature in [&healthy, &hurt] {
        shard.assert_sql(&format!(
            "UPDATE game_world_entity SET faction_template = {FRIENDS} WHERE guid = {creature}"
        ));
    }
    shard.assert_call("debug_set_health", &[&hurt, "300"]);
    pull(&shard, &hurt);
    pull(&shard, &healthy);

    advance_ms(&shard, 1_500);

    assert_eq!(
        aura_casters(&shard, &hurt, FIRST_SPELL),
        [healthy.clone()],
        "the healthy creature casts on its ally that lacks 70% of its health"
    );
    assert!(
        !has_aura(&shard, &healthy, FIRST_SPELL),
        "the hurt creature finds no injured friend but itself, which the slot excludes"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_melee_only_slot_waits_for_melee_reach_and_a_not_in_melee_slot_casts_at_range() {
    let shard = stage("spell-list-melee-flags");
    aura_spell(&shard, FIRST_SPELL, T_SELF, 100);
    aura_spell(&shard, SECOND_SPELL, T_SELF, 100);
    give_wolves_the_list(
        &shard,
        &[
            Slot {
                cast_flags: cast_flag::ONLY_IN_MELEE,
                ..Slot::at_once(1, FIRST_SPELL, TARGET_VICTIM)
            },
            Slot {
                cast_flags: cast_flag::NOT_IN_MELEE,
                ..Slot::at_once(2, SECOND_SPELL, TARGET_VICTIM)
            },
        ],
    );
    let creature = wolf(&shard, 25.0);
    pull(&shard, &creature);

    advance_ms(&shard, 600);
    assert!(
        has_aura(&shard, &creature, SECOND_SPELL),
        "25 yards from its victim the creature casts the slot that needs it out of melee"
    );
    assert!(
        !has_aura(&shard, &creature, FIRST_SPELL),
        "the melee-only slot does not cast at range"
    );

    advance_ms(&shard, 9_000);
    assert!(
        has_aura(&shard, &creature, FIRST_SPELL),
        "the melee-only slot stayed ready and cast once the creature reached its victim"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_main_ranged_spell_holds_the_creature_at_range_until_it_cannot_cast() {
    let shard = stage("spell-list-main-ranged");
    aura_spell(&shard, FIRST_SPELL, T_SELF, 30);
    give_wolves_the_list(
        &shard,
        &[Slot {
            cast_flags: cast_flag::MAIN_RANGED_SPELL,
            repeat_ms: (0, 0),
            ..Slot::at_once(1, FIRST_SPELL, TARGET_VICTIM)
        }],
    );
    let creature = wolf(&shard, 20.0);
    pull(&shard, &creature);

    advance_ms(&shard, 5_000);
    let held_at = yards_from_character(&shard, &creature);
    assert!(
        held_at > 15.0,
        "a creature whose main ranged spell casts stays where it stood, {held_at} yd away"
    );
    assert_eq!(list_states(&shard, &creature)[0]["holds_position"], "true");

    shard.assert_sql(&format!(
        "UPDATE game_spell SET range_yd = 5 WHERE spell_id = {FIRST_SPELL}"
    ));
    advance_ms(&shard, 6_000);
    let closed_to = yards_from_character(&shard, &creature);
    assert!(
        closed_to < 10.5,
        "out of range the creature closes until the spell reaches again, {closed_to} yd away"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_creature_with_an_eventai_cast_rule_still_casts_its_spell_list() {
    let shard = stage("spell-list-with-eventai");
    aura_spell(&shard, FIRST_SPELL, T_SELF, 0);
    aura_spell(&shard, SECOND_SPELL, T_SELF, 0);
    let rules = format!(
        "900101,timer-combat:0:0,100,4294967295,once,all,ordinary,any-posture,\
         cast:{SECOND_SPELL}:self:0:1:0:0:0"
    );
    shard.assert_call(
        "import_creature_ai_definitions",
        &[&lyracore_shared::eventai::encode_definition(
            &format!("entry:{TEST_WOLF_ENTRY}"),
            &rules,
        )],
    );
    give_wolves_the_list(&shard, &[Slot::at_once(1, FIRST_SPELL, TARGET_CASTER)]);
    let creature = wolf(&shard, 2.0);
    pull(&shard, &creature);

    advance_ms(&shard, 2_000);

    assert!(
        has_aura(&shard, &creature, SECOND_SPELL),
        "the EventAI rule casts"
    );
    assert!(
        has_aura(&shard, &creature, FIRST_SPELL),
        "the Spell List casts beside the EventAI rule, as vmangos CreatureEventAI::UpdateAI does"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_creatures_list_timers_end_with_its_engagement() {
    let shard = stage("spell-list-engagement-end");
    aura_spell(&shard, FIRST_SPELL, T_SELF, 0);
    give_wolves_the_list(&shard, &[Slot::at_once(1, FIRST_SPELL, TARGET_CASTER)]);
    let creature = wolf(&shard, 2.0);
    pull(&shard, &creature);
    advance_ms(&shard, 600);
    let states = list_states(&shard, &creature);
    assert_eq!(states.len(), 1, "a fighting creature keeps its list timers");
    assert!(number::<u64>(&states[0], "next_pass_ms") > 0);

    shard.assert_call("debug_kill_creature", &["1", &creature]);

    assert!(
        list_states(&shard, &creature).is_empty(),
        "vmangos OnCombatStop resets the list, so the next Engagement rolls its delays again"
    );
}
