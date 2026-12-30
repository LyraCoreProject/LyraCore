mod support;

use lyracore_package_delta::fixture_ids::TEST_WOLF_ENTRY;
use lyracore_package_delta::packed_spell_effect_id;
use lyracore_shared::constants::unit_flags;
use lyracore_shared::spell::taxonomy::{
    A_ABSORB, A_INERT, A_PERIODIC_TRIGGER, CAST_FLAG_ALWAYS_HIT, E_DAMAGE, E_WEAPON_STRIKE, P_RAW,
    SPELL_ATTR_USES_RANGED_SLOT, TOTEM_TYPE, T_AREA_ENEMY_AT_CASTER, T_SELF, T_TARGET_ANY,
    T_TARGET_ENEMY,
};
use support::{number, wolves_beside, Field, Standalone};

const CHARACTER: &str = "1";
const AGGRESSOR_FACTION: u32 = 9_201;
const VICTIM_FACTION: u32 = 9_202;
const CHARACTER_FACTION: u32 = 9_203;
const VICTIM_GROUP: u32 = 0x10;
const AGGRESSOR_GROUP: u32 = 0x20;
const PASSIVE: u8 = 0;
const DEFENSIVE: u8 = 1;
const FULL_HEALTH: u32 = 100_000;
// 50 ms scheduler ticks.
const SPELL_IMPACT: &str = "1";
const SEVERAL_SWINGS: &str = "300";
const FIRST_SWING: &str = "4";
const SPELL: u32 = 5_160_001;
const PERIODIC: u32 = 5_160_002;
const PHYSICAL: u8 = 1;

struct Fight {
    shard: Standalone,
    aggressor: String,
    victim: String,
}

impl Fight {
    // The aggressor is hostile to the victim, which is neutral and starts no fight of its own.
    fn stage(name: &str, victim_reaction: u8) -> Self {
        let mut shard = Standalone::start(name);
        shard.publish_module();
        shard.assert_call("claim_operator", &[]);
        shard.assert_call("install_guid_range", &["0"]);
        shard.assert_call("debug_spawn_player_entity", &[CHARACTER]);
        shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
        shard.assert_sql(&format!(
            "UPDATE game_world_entity SET godmode = true WHERE guid = {CHARACTER}"
        ));
        for (id, group, enemy_group) in [
            (AGGRESSOR_FACTION, AGGRESSOR_GROUP, VICTIM_GROUP),
            (VICTIM_FACTION, VICTIM_GROUP, 0),
        ] {
            shard.insert_row(
                "game_faction_template",
                &[
                    ("id", &id),
                    ("faction", &id),
                    ("faction_group", &group),
                    ("enemy_group", &enemy_group),
                ],
            );
        }
        let [aggressor, victim]: [String; 2] = wolves_beside(&shard, CHARACTER, &[2.0, 4.0])
            .try_into()
            .unwrap();
        for (guid, faction, reaction) in [
            (&aggressor, AGGRESSOR_FACTION, DEFENSIVE),
            (&victim, VICTIM_FACTION, victim_reaction),
        ] {
            shard.assert_sql(&format!(
                "UPDATE game_world_entity SET simulation_indexed = true, health = {FULL_HEALTH}, \
                 max_health = {FULL_HEALTH}, faction_template = {faction} WHERE guid = {guid}"
            ));
            shard.assert_sql(&format!(
                "DELETE FROM game_creature_ai_state WHERE creature_guid = {guid}"
            ));
            shard.insert_row(
                "game_creature_ai_state",
                &[
                    ("creature_guid", guid),
                    ("engagement_id", &1),
                    ("react_state", &reaction),
                ],
            );
        }
        Self {
            shard,
            aggressor,
            victim,
        }
    }

    fn advance(&self, ticks: &str) {
        self.shard.assert_call("debug_advance_roll_batch", &[ticks]);
    }

    fn spell_hit(&self, caster: &str) {
        self.shard.assert_call(
            "debug_stage_virtual_spell_impact",
            &[caster, &self.victim, "10", "50000"],
        );
        self.advance(SPELL_IMPACT);
    }

    /// The aggressor casts a harmful Spell that always hits, and any flight ends.
    fn harmful_cast(&self, effect: u8, target: u8, speed_yps: f32) {
        self.insert_harmful_spell(effect, target, speed_yps);
        let aimed_at = if target == T_AREA_ENEMY_AT_CASTER {
            &self.aggressor
        } else {
            &self.victim
        };
        self.cast(&self.aggressor, SPELL, aimed_at);
    }

    fn insert_harmful_spell(&self, effect: u8, target: u8, speed_yps: f32) {
        self.insert_spell(
            SPELL,
            &[
                ("is_negative", &true),
                ("cast_flags", &CAST_FLAG_ALWAYS_HIT),
                ("speed_yps", &speed_yps),
                ("school_mask", &PHYSICAL),
            ],
            &[
                ("kind", &effect),
                ("target", &target),
                ("base_points", &10),
                ("p_0", &100),
                ("p_0_kind", &P_RAW),
                ("radius_yd", &10),
            ],
        );
    }

    fn insert_spell(&self, spell: u32, header: &[Field], effect: &[Field]) {
        let mut row: Vec<Field> = vec![
            ("spell_id", &spell),
            ("name", &"Fixture"),
            ("range_yd", &30),
            ("duration_ms", &60_000),
        ];
        row.extend_from_slice(header);
        self.shard.insert_row("game_spell", &row);
        let id = packed_spell_effect_id(spell, 0);
        let mut row: Vec<Field> = vec![("id", &id), ("spell_id", &spell), ("effect_index", &0)];
        row.extend_from_slice(effect);
        self.shard.insert_row("game_spell_effect", &row);
    }

    fn cast(&self, caster: &str, spell: u32, target: &str) {
        self.shard
            .assert_call("debug_force_cast_at", &[caster, &spell.to_string(), target]);
        self.advance("20");
    }

    fn give_aggressor_to_character(&self) {
        self.shard.assert_sql(&format!(
            "UPDATE game_world_entity SET owner_guid = {CHARACTER} WHERE guid = {}",
            self.aggressor
        ));
    }

    fn befriend(&self, faction: u32, friend_group: u32) {
        self.shard.assert_sql(&format!(
            "UPDATE game_faction_template SET enemy_group = 0, friend_group = {friend_group} \
             WHERE id = {faction}"
        ));
    }

    fn victim_holds_debuff(&self) -> bool {
        let held = format!(
            "SELECT id FROM game_aura WHERE target_guid = {} AND spell_id = {SPELL}",
            self.victim
        );
        !self.shard.query_rows(&held).is_empty()
    }

    fn assert_victim_fights_the_aggressor(&self) {
        assert_eq!(self.target_of(&self.victim).as_ref(), Some(&self.aggressor));
        assert!(self.victims_threat(&self.aggressor).is_some());
    }

    // Threat makes a creature attack its source.
    fn melee(&self) {
        self.shard
            .assert_call("debug_add_threat", &[&self.aggressor, &self.victim, "1000"]);
        self.advance(SEVERAL_SWINGS);
        assert_eq!(
            self.target_of(&self.aggressor).as_ref(),
            Some(&self.victim),
            "the aggressor attacks"
        );
        assert!(self.health(&self.victim) < FULL_HEALTH, "a swing landed");
    }

    fn target_of(&self, creature: &str) -> Option<String> {
        self.shard
            .query_rows(&format!(
                "SELECT target_guid FROM game_melee_attack WHERE attacker_guid = {creature}"
            ))
            .pop()
            .map(|row| row["target_guid"].clone())
    }

    fn in_combat(&self, guid: &str) -> bool {
        let flags: u32 = number(
            &self.shard.query_rows(&format!(
                "SELECT unit_flags FROM game_world_entity WHERE guid = {guid}"
            ))[0],
            "unit_flags",
        );
        flags & unit_flags::IN_COMBAT != 0
    }

    fn victims_threat(&self, source: &str) -> Option<i64> {
        self.shard
            .query_rows(&format!(
                "SELECT threat FROM game_threat \
                 WHERE creature_guid = {} AND source_guid = {source}",
                self.victim
            ))
            .pop()
            .map(|row| number(&row, "threat"))
    }

    fn health(&self, guid: &str) -> u32 {
        number(
            &self.shard.query_rows(&format!(
                "SELECT health FROM game_world_entity WHERE guid = {guid}"
            ))[0],
            "health",
        )
    }

    fn loot_tag(&self) -> Option<String> {
        self.shard
            .query_rows(&format!(
                "SELECT character_guid FROM game_creature_quest_tap WHERE creature_guid = {}",
                self.victim
            ))
            .pop()
            .map(|row| row["character_guid"].clone())
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_creature_hit_in_melee_by_another_creature_hits_back_without_a_loot_tag() {
    let fight = Fight::stage("fights-back-melee", DEFENSIVE);
    fight.melee();

    assert_eq!(
        fight.target_of(&fight.victim).as_ref(),
        Some(&fight.aggressor)
    );
    assert!(fight.victims_threat(&fight.aggressor) > Some(0));
    assert!(fight.health(&fight.aggressor) < FULL_HEALTH);
    assert_eq!(fight.loot_tag(), None);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_creature_hit_by_another_creatures_spell_hits_back_without_a_loot_tag() {
    let fight = Fight::stage("fights-back-spell", DEFENSIVE);
    fight.spell_hit(&fight.aggressor);

    assert_eq!(
        fight.target_of(&fight.victim).as_ref(),
        Some(&fight.aggressor)
    );
    assert_eq!(fight.victims_threat(&fight.aggressor), Some(10));
    fight.advance(SEVERAL_SWINGS);
    assert!(fight.health(&fight.aggressor) < FULL_HEALTH);
    assert_eq!(fight.loot_tag(), None);

    fight.spell_hit(CHARACTER);
    assert_eq!(fight.loot_tag().as_deref(), Some(CHARACTER));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_creature_that_fought_back_leaves_combat_when_the_other_creature_dies() {
    let fight = Fight::stage("fights-back-until-death", DEFENSIVE);
    fight.melee();
    fight.assert_victim_fights_the_aggressor();
    assert!(fight.in_combat(&fight.victim));

    fight
        .shard
        .assert_call("debug_kill_creature", &[&fight.victim, &fight.aggressor]);
    fight.advance(SEVERAL_SWINGS);

    assert_eq!(fight.target_of(&fight.victim), None);
    assert_eq!(fight.victims_threat(&fight.aggressor), None);
    assert!(!fight.in_combat(&fight.victim));
    assert_eq!(fight.loot_tag(), None);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_passive_creature_hit_by_another_creature_gains_threat_but_does_not_attack() {
    let fight = Fight::stage("passive-under-creature-attack", PASSIVE);
    fight.spell_hit(&fight.aggressor);
    fight.melee();

    assert_eq!(fight.target_of(&fight.victim), None);
    assert!(fight.victims_threat(&fight.aggressor) >= Some(10));
    assert_eq!(fight.health(&fight.aggressor), FULL_HEALTH);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_creature_already_fighting_keeps_its_victim_when_another_creature_hits_it() {
    let fight = Fight::stage("engaged-under-creature-attack", DEFENSIVE);
    fight.spell_hit(CHARACTER);
    fight.spell_hit(&fight.aggressor);

    assert_eq!(fight.target_of(&fight.victim).as_deref(), Some(CHARACTER));
    assert_eq!(fight.victims_threat(&fight.aggressor), Some(10));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_characters_creature_keeps_no_threat_list_against_another_creature() {
    let fight = Fight::stage("owned-under-creature-attack", DEFENSIVE);
    fight.shard.assert_sql(&format!(
        "UPDATE game_world_entity SET owner_guid = {CHARACTER} WHERE guid = {}",
        fight.victim
    ));
    fight.spell_hit(&fight.aggressor);

    assert_eq!(fight.health(&fight.victim), FULL_HEALTH - 10);
    assert_eq!(fight.victims_threat(&fight.aggressor), None);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_creature_fights_back_when_another_creatures_debuff_lands_without_damage() {
    for (name, target, speed_yps) in [
        ("instant-debuff", T_TARGET_ENEMY, 0.0),
        ("flying-debuff", T_TARGET_ENEMY, 20.0),
        ("area-debuff", T_AREA_ENEMY_AT_CASTER, 0.0),
        ("any-target-debuff", T_TARGET_ANY, 0.0),
    ] {
        let fight = Fight::stage(name, DEFENSIVE);
        fight.harmful_cast(A_INERT, target, speed_yps);

        assert!(fight.victim_holds_debuff(), "{name}");
        assert_eq!(fight.health(&fight.victim), FULL_HEALTH, "{name}");
        fight.assert_victim_fights_the_aggressor();
        assert_eq!(fight.loot_tag(), None, "{name}");
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_creature_fights_back_when_a_shield_absorbs_another_creatures_whole_spell() {
    for (name, effect, attributes, speed_yps) in [
        ("absorbed-spell", E_DAMAGE, 0, 0.0),
        (
            "absorbed-shot",
            E_WEAPON_STRIKE,
            SPELL_ATTR_USES_RANGED_SLOT,
            20.0,
        ),
    ] {
        let fight = Fight::stage(name, DEFENSIVE);
        fight.shard.assert_call(
            "debug_fill_aura_slots",
            &[&fight.victim, &fight.victim, "false", "1"],
        );
        fight.shard.assert_sql(&format!(
            "UPDATE game_aura SET eff_kind = {A_ABSORB}, eff_p0 = 127, amount_remaining = 1000 \
             WHERE target_guid = {}",
            fight.victim
        ));
        fight.insert_harmful_spell(effect, T_TARGET_ENEMY, speed_yps);
        fight.shard.assert_sql(&format!(
            "UPDATE game_spell SET attributes = {attributes} WHERE spell_id = {SPELL}"
        ));
        fight.cast(&fight.aggressor, SPELL, &fight.victim);

        assert_eq!(fight.health(&fight.victim), FULL_HEALTH);
        let shield = fight.shard.query_rows(&format!(
            "SELECT amount_remaining FROM game_aura WHERE target_guid = {}",
            fight.victim
        ));
        let left: i32 = number(&shield[0], "amount_remaining");
        if effect == E_DAMAGE {
            assert_eq!(left, 990, "{name}");
        } else {
            assert!(left < 1000, "{name}");
        }
        assert_eq!(
            fight.target_of(&fight.victim).as_ref(),
            Some(&fight.aggressor)
        );
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_debuff_between_friendly_creatures_starts_no_fight() {
    for (name, faction, friend_group) in [
        ("friendly-aggressor", AGGRESSOR_FACTION, VICTIM_GROUP),
        ("friendly-victim", VICTIM_FACTION, AGGRESSOR_GROUP),
    ] {
        let fight = Fight::stage(name, DEFENSIVE);
        fight.befriend(AGGRESSOR_FACTION, 0);
        fight.befriend(faction, friend_group);
        fight.harmful_cast(A_INERT, T_TARGET_ANY, 0.0);

        assert!(fight.victim_holds_debuff(), "{name}");
        assert_eq!(fight.target_of(&fight.victim), None, "{name}");
        assert_eq!(fight.victims_threat(&fight.aggressor), None, "{name}");
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_characters_debuff_lists_it_on_a_neutral_creature_but_not_on_a_friendly_one() {
    for (name, friend_group, threat) in [
        ("character-debuffs-neutral", 0, Some(0)),
        ("character-debuffs-friend", VICTIM_GROUP, None),
    ] {
        let fight = Fight::stage(name, PASSIVE);
        fight.shard.insert_row(
            "game_faction_template",
            &[
                ("id", &CHARACTER_FACTION),
                ("faction", &CHARACTER_FACTION),
                ("friend_group", &friend_group),
            ],
        );
        fight.shard.assert_sql(&format!(
            "UPDATE game_world_entity SET faction_template = {CHARACTER_FACTION} \
             WHERE guid = {CHARACTER}"
        ));
        fight.insert_harmful_spell(A_INERT, T_TARGET_ANY, 0.0);
        fight.cast(CHARACTER, SPELL, &fight.victim);

        assert!(fight.victim_holds_debuff(), "{name}");
        assert_eq!(fight.target_of(&fight.victim), None, "{name}");
        assert_eq!(fight.victims_threat(CHARACTER), threat, "{name}");
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_debuff_that_an_aura_triggers_starts_a_fight_only_when_it_flies() {
    for (name, owned, speed_yps) in [
        ("owned-aura-debuff", true, 0.0),
        ("aura-debuff", false, 0.0),
        ("flying-aura-debuff", false, 20.0),
    ] {
        let fight = Fight::stage(name, DEFENSIVE);
        if owned {
            fight.give_aggressor_to_character();
        }
        fight.insert_harmful_spell(A_INERT, T_AREA_ENEMY_AT_CASTER, speed_yps);
        fight.insert_spell(
            PERIODIC,
            &[],
            &[
                ("kind", &A_PERIODIC_TRIGGER),
                ("target", &T_SELF),
                ("period_ms", &500),
                ("trigger_spell", &SPELL),
            ],
        );
        fight.cast(&fight.aggressor, PERIODIC, &fight.aggressor);

        assert!(fight.victim_holds_debuff(), "{name}");
        if speed_yps > 0.0 {
            fight.assert_victim_fights_the_aggressor();
        } else {
            assert_eq!(fight.target_of(&fight.victim), None, "{name}");
            assert_eq!(fight.victims_threat(&fight.aggressor), None, "{name}");
            assert_eq!(fight.victims_threat(CHARACTER), None, "{name}");
        }
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_creature_fights_back_when_it_is_immune_to_another_creatures_area_spell() {
    let fight = Fight::stage("immune-to-area", DEFENSIVE);
    fight.shard.assert_sql(&format!(
        "UPDATE game_creature_template SET school_immune_mask = {PHYSICAL} \
         WHERE entry = {TEST_WOLF_ENTRY}"
    ));
    fight.insert_harmful_spell(A_INERT, T_AREA_ENEMY_AT_CASTER, 0.0);
    fight.shard.assert_call(
        "debug_force_cast_at",
        &[&fight.aggressor, &SPELL.to_string(), &fight.aggressor],
    );

    assert!(!fight.victim_holds_debuff());
    fight.assert_victim_fights_the_aggressor();
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_totem_does_not_answer_another_creatures_attack() {
    let fight = Fight::stage("totem-under-creature-attack", DEFENSIVE);
    fight.shard.assert_sql(&format!(
        "UPDATE game_creature_template SET creature_type = {TOTEM_TYPE} \
         WHERE entry = {TEST_WOLF_ENTRY}"
    ));
    fight.spell_hit(&fight.aggressor);

    assert_eq!(fight.health(&fight.victim), FULL_HEALTH - 10);
    assert_eq!(fight.target_of(&fight.victim), None);
    assert_eq!(fight.victims_threat(&fight.aggressor), None);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn the_first_swing_of_a_characters_creature_turns_its_target_even_when_it_misses() {
    for (name, victim_level, lands) in [("owned-hit", 1, true), ("owned-miss", 60, false)] {
        let fight = Fight::stage(name, DEFENSIVE);
        let aggressor = &fight.aggressor;
        fight.give_aggressor_to_character();
        fight.shard.assert_sql(&format!(
            "UPDATE game_world_entity SET level = {victim_level} WHERE guid = {}",
            fight.victim
        ));
        fight.shard.insert_row(
            "game_conformance_swing_random",
            &[("character_guid", aggressor), ("state", &1)],
        );
        fight
            .shard
            .assert_call("debug_engage", &[aggressor, &fight.victim]);
        fight.shard.force_melee_swing(aggressor.parse().unwrap());
        fight.advance(FIRST_SWING);

        assert_eq!(fight.health(&fight.victim) < FULL_HEALTH, lands, "{name}");
        assert_eq!(
            fight.target_of(&fight.victim).as_ref(),
            Some(aggressor),
            "{name}"
        );
    }
}
