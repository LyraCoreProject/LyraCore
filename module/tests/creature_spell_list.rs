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
    target_params: (u32, u32),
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
            target_params: (0, 0),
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
    insert_slots(shard, LIST, slots);
}

fn insert_slots(shard: &Standalone, list: u32, slots: &[Slot]) {
    for slot in slots {
        shard.insert_row(
            "game_creature_spell_list_slot",
            &[
                ("id", &(u64::from(list) * 8 + u64::from(slot.slot) - 1)),
                ("list_id", &list),
                ("slot", &slot.slot),
                ("spell_id", &slot.spell),
                ("probability", &slot.probability),
                ("cast_target", &slot.cast_target),
                ("target_param_1", &slot.target_params.0),
                ("target_param_2", &slot.target_params.1),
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
    // An Aura displaces every Aura of another spell with its name, so each spell has its own.
    let name = format!("Spell list fixture {spell_id}");
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &spell_id),
            ("name", &name),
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

/// Puts the creature `yards` from the Character with no leg in flight, so no test waits on a path.
fn place(shard: &Standalone, creature: &str, yards: f32) {
    let character = &shard.query_rows("SELECT x, y FROM game_world_entity WHERE guid = 1")[0];
    let (x, y) = (number::<f32>(character, "x") + yards, &character["y"]);
    shard.assert_sql(&format!(
        "DELETE FROM game_creature_spline WHERE guid = {creature}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET x = {x}, y = {y} WHERE guid = {creature}"
    ));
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
fn a_spawn_slot_casts_on_the_named_spawn_among_creatures_of_the_same_entry() {
    let shard = stage("spell-list-spawn");
    aura_spell(&shard, FIRST_SPELL, T_TARGET_ANY, 30);
    let caster = wolf(&shard, 2.0);
    let target = wolf(&shard, 6.0);
    let spawn = lyracore_shared::guid::creature_spawn_id(target.parse().unwrap());
    give_wolves_the_list(
        &shard,
        &[Slot {
            target_params: (spawn, TEST_WOLF_ENTRY),
            ..Slot::at_once(1, FIRST_SPELL, 11)
        }],
    );
    pull(&shard, &caster);
    advance_ms(&shard, 1_500);
    assert!(aura_casters(&shard, &target, FIRST_SPELL).contains(&caster));
    assert!(!has_aura(&shard, &caster, FIRST_SPELL));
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
        std::slice::from_ref(&healthy),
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

    place(&shard, &creature, 2.0);
    advance_ms(&shard, 1_800);
    assert!(
        has_aura(&shard, &creature, FIRST_SPELL),
        "the melee-only slot stayed ready and cast at the first pass inside melee reach"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_main_ranged_spell_holds_the_creature_until_it_cannot_cast() {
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

    advance_ms(&shard, 1_500);
    let held_at = yards_from_character(&shard, &creature);
    advance_ms(&shard, 2_500);
    assert_eq!(list_states(&shard, &creature)[0]["holds_position"], "true");
    let still_at = yards_from_character(&shard, &creature);
    assert!(
        (held_at - still_at).abs() < 0.1,
        "a creature whose main ranged spell casts stays where it stood: {held_at} then {still_at} yd"
    );

    shard.assert_sql(&format!(
        "UPDATE game_spell SET range_yd = 5 WHERE spell_id = {FIRST_SPELL}"
    ));
    advance_ms(&shard, 1_800);
    assert_eq!(
        list_states(&shard, &creature)[0]["holds_position"],
        "false",
        "the first pass that finds the victim out of range frees the creature to chase and swing"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_list_creature_stands_still_through_a_cast_that_moving_would_end() {
    // vmangos `SPELL_INTERRUPT_FLAG_MOVEMENT`.
    const INTERRUPTED_BY_MOVEMENT: u32 = 0x01;
    let shard = stage("spell-list-cast-time");
    aura_spell(&shard, FIRST_SPELL, T_SELF, 100);
    shard.assert_sql(&format!(
        "UPDATE game_spell SET cast_time_ms = 3000, interrupt_flags = {INTERRUPTED_BY_MOVEMENT} \
         WHERE spell_id = {FIRST_SPELL}"
    ));
    give_wolves_the_list(&shard, &[Slot::at_once(1, FIRST_SPELL, TARGET_VICTIM)]);
    let creature = wolf(&shard, 20.0);
    pull(&shard, &creature);

    advance_ms(&shard, 1_500);
    let casting = |shard: &Standalone| {
        !shard
            .query_rows(&format!(
                "SELECT spell_id FROM game_pending_cast WHERE caster_guid = {creature}"
            ))
            .is_empty()
    };
    assert!(casting(&shard), "the slot's 3 s cast is in progress");
    let cast_from = yards_from_character(&shard, &creature);

    advance_ms(&shard, 1_000);
    assert!(casting(&shard));
    let still_at = yards_from_character(&shard, &creature);
    assert!(
        (cast_from - still_at).abs() < 0.1,
        "the casting creature does not chase: {cast_from} then {still_at} yd"
    );

    advance_ms(&shard, 1_500);
    assert!(
        has_aura(&shard, &creature, FIRST_SPELL),
        "the cast the creature stood through lands"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_list_slot_casts_again_after_its_repeat_delay_while_its_spell_is_on_cooldown() {
    let shard = stage("spell-list-cooldown");
    aura_spell(&shard, FIRST_SPELL, T_SELF, 0);
    shard.assert_sql(&format!(
        "UPDATE game_spell SET cooldown_ms = 180000, duration_ms = 2000, cast_time_ms = 500 \
         WHERE spell_id = {FIRST_SPELL}"
    ));
    give_wolves_the_list(
        &shard,
        &[Slot {
            repeat_ms: (6_000, 6_000),
            ..Slot::at_once(1, FIRST_SPELL, TARGET_CASTER)
        }],
    );
    let creature = wolf(&shard, 2.0);
    pull(&shard, &creature);

    advance_ms(&shard, 1_200);
    assert!(has_aura(&shard, &creature, FIRST_SPELL));
    assert!(
        !shard
            .query_rows(&format!(
                "SELECT spell_id FROM game_spell_cd WHERE caster_guid = {creature}"
            ))
            .is_empty(),
        "the cast started the spell's 3 min cooldown"
    );

    advance_ms(&shard, 3_800);
    assert!(
        !has_aura(&shard, &creature, FIRST_SPELL),
        "the 2 s Aura of the first cast ran out"
    );

    advance_ms(&shard, 2_500);
    assert!(
        has_aura(&shard, &creature, FIRST_SPELL),
        "the second cast, 6 s after the first, starts and completes inside the cooldown"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_list_creature_with_an_authored_flat_cast_casts_that_spell_and_not_its_list() {
    let shard = stage("spell-list-authored-flat-cast");
    aura_spell(&shard, FIRST_SPELL, T_SELF, 0);
    aura_spell(&shard, SECOND_SPELL, T_SELF, 30);
    give_wolves_the_list(&shard, &[Slot::at_once(1, FIRST_SPELL, TARGET_CASTER)]);
    shard.insert_row(
        "game_creature_cast",
        &[
            ("creature_entry", &TEST_WOLF_ENTRY),
            ("spell_id", &SECOND_SPELL),
        ],
    );
    let creature = wolf(&shard, 2.0);
    pull(&shard, &creature);

    advance_ms(&shard, 6_000);

    assert!(
        has_aura(&shard, &creature, SECOND_SPELL),
        "the authored Flat Cast casts as it does without a Spell List"
    );
    assert!(
        !has_aura(&shard, &creature, FIRST_SPELL),
        "an authored Flat Cast row outranks the Spell List of its creature entry"
    );
    assert!(list_states(&shard, &creature).is_empty());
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

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_aggro_script_replaces_or_clears_the_template_list_until_combat_stops() {
    let shard = stage("spell-list-command");
    aura_spell(&shard, FIRST_SPELL, T_SELF, 0);
    aura_spell(&shard, SECOND_SPELL, T_SELF, 0);
    give_wolves_the_list(&shard, &[Slot::at_once(1, FIRST_SPELL, TARGET_CASTER)]);
    insert_slots(
        &shard,
        LIST + 1,
        &[Slot::at_once(1, SECOND_SPELL, TARGET_CASTER)],
    );
    for list in [LIST + 1, 0] {
        let choices = vec![list.to_string(); 100].join(".");
        let rules = format!(
            "900101,aggro,100,4294967295,once,all,ordinary,any-posture,spell-list:{choices}"
        );
        shard.assert_call(
            "import_creature_ai_definitions",
            &[&lyracore_shared::eventai::encode_definition(
                &format!("entry:{TEST_WOLF_ENTRY}"),
                &rules,
            )],
        );
        let creature = wolf(&shard, 2.0);
        pull(&shard, &creature);
        advance_ms(&shard, 2000);
        assert!(!has_aura(&shard, &creature, FIRST_SPELL));
        assert_eq!(has_aura(&shard, &creature, SECOND_SPELL), list != 0);
        assert_eq!(list_states(&shard, &creature).len(), 1);
        shard.assert_call("debug_kill_creature", &["1", &creature]);
        assert!(list_states(&shard, &creature).is_empty());
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_caster_slot_names_the_creature_as_a_unit_in_both_spell_packets() {
    // Decaying Horror 1813 uses TARGET_CASTER for 17052 in spell list 18130.
    const SPELL: u32 = 17052;
    let shard = stage("spell-list-self-packets");
    aura_spell(&shard, SPELL, T_SELF, 0);
    give_wolves_the_list(&shard, &[Slot::at_once(1, SPELL, TARGET_CASTER)]);
    assert_explicit_creature_target(&shard, SPELL);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_bone_armor_aggro_script_names_its_caster_in_both_spell_packets() {
    // Thuzadin Necromancer 10400, creature_ai_scripts 1040001.
    let shard = stage("aggro-bone-armor");
    aura_spell(&shard, 16431, T_SELF, 0);
    let rules =
        "1040001,aggro,100,4294967295,once,all,ordinary,any-posture,cast:16431:self:0:0:0:0:0";
    shard.assert_call(
        "import_creature_ai_definitions",
        &[&lyracore_shared::eventai::encode_definition(
            &format!("entry:{TEST_WOLF_ENTRY}"),
            rules,
        )],
    );
    assert_explicit_creature_target(&shard, 16431);
}

fn assert_explicit_creature_target(shard: &Standalone, spell: u32) {
    use serde_json::json;
    let mut wire = shard.connect_reducers(&["SELECT * FROM game_native_packet"]);
    wire.call("native_world_open", json!([42])).unwrap();
    wire.call("debug_native_enter_world", json!([1])).unwrap();
    let creature = wolf(shard, 2.0);
    let mut packed = Vec::new();
    lyracore_protocol::codec::write_packed_guid_u64(&mut packed, creature.parse().unwrap());
    let mut target = vec![2, 0];
    target.extend_from_slice(&packed);
    pull(shard, &creature);
    wire.call("debug_advance_roll_batch", json!([20])).unwrap();
    let mut seen = Vec::new();
    for packet in wire.drain_packets() {
        if let Some(opcode @ (305 | 306)) = packet.opcode {
            let body = &packet.body;
            if body.starts_with(&packed)
                && body[packed.len() * 2..].starts_with(&spell.to_le_bytes())
            {
                assert!(body.ends_with(&target), "opcode {opcode}, body {body:?}");
                seen.push(opcode);
            }
        }
    }
    assert_eq!(seen, [305, 306]);
}
