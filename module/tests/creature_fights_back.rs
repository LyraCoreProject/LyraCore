mod support;

use lyracore_package_delta::fixture_ids::TEST_WOLF_ENTRY;
use lyracore_package_delta::packed_spell_effect_id;
use lyracore_shared::spell::taxonomy::{
    A_ABSORB, A_INERT, CAST_FLAG_ALWAYS_HIT, E_DAMAGE, TOTEM_TYPE, T_AREA_ENEMY_AT_CASTER,
    T_TARGET_ANY, T_TARGET_ENEMY,
};
use support::{number, wolves_beside, Standalone};

const CHARACTER: &str = "1";
const AGGRESSOR_FACTION: u32 = 9_201;
const VICTIM_FACTION: u32 = 9_202;
const VICTIM_GROUP: u32 = 0x10;
const PASSIVE: u8 = 0;
const DEFENSIVE: u8 = 1;
const FULL_HEALTH: u32 = 100_000;
// 50 ms scheduler ticks.
const SPELL_IMPACT: &str = "1";
const SEVERAL_SWINGS: &str = "300";
const FIRST_SWING: &str = "4";
const SPELL: u32 = 5_160_001;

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
            (AGGRESSOR_FACTION, 0, VICTIM_GROUP),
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
        self.shard.insert_row(
            "game_spell",
            &[
                ("spell_id", &SPELL),
                ("name", &"Harmful fixture"),
                ("range_yd", &30),
                ("duration_ms", &60_000),
                ("is_negative", &true),
                ("cast_flags", &CAST_FLAG_ALWAYS_HIT),
                ("speed_yps", &speed_yps),
            ],
        );
        self.shard.insert_row(
            "game_spell_effect",
            &[
                ("id", &packed_spell_effect_id(SPELL, 0)),
                ("spell_id", &SPELL),
                ("effect_index", &0),
                ("kind", &effect),
                ("target", &target),
                ("base_points", &10),
                ("radius_yd", &10),
            ],
        );
        let aimed_at = if target == T_AREA_ENEMY_AT_CASTER {
            &self.aggressor
        } else {
            &self.victim
        };
        self.shard.assert_call(
            "debug_force_cast_at",
            &[&self.aggressor, &SPELL.to_string(), aimed_at],
        );
        self.advance("20");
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
    let fight = Fight::stage("absorbed-spell", DEFENSIVE);
    fight.shard.assert_call(
        "debug_fill_aura_slots",
        &[&fight.victim, &fight.victim, "false", "1"],
    );
    fight.shard.assert_sql(&format!(
        "UPDATE game_aura SET eff_kind = {A_ABSORB}, eff_p0 = 127, amount_remaining = 1000 \
         WHERE target_guid = {}",
        fight.victim
    ));
    fight.harmful_cast(E_DAMAGE, T_TARGET_ENEMY, 0.0);

    assert_eq!(fight.health(&fight.victim), FULL_HEALTH);
    let shield = fight.shard.query_rows(&format!(
        "SELECT amount_remaining FROM game_aura WHERE target_guid = {}",
        fight.victim
    ));
    assert_eq!(number::<i32>(&shield[0], "amount_remaining"), 990);
    assert_eq!(
        fight.target_of(&fight.victim).as_ref(),
        Some(&fight.aggressor)
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_debuff_from_a_friendly_creature_starts_no_fight() {
    let fight = Fight::stage("friendly-debuff", DEFENSIVE);
    fight.shard.assert_sql(&format!(
        "UPDATE game_faction_template SET enemy_group = 0, friend_group = {VICTIM_GROUP} \
         WHERE id = {AGGRESSOR_FACTION}"
    ));
    fight.harmful_cast(A_INERT, T_TARGET_ANY, 0.0);

    assert!(fight.victim_holds_debuff());
    assert_eq!(fight.target_of(&fight.victim), None);
    assert_eq!(fight.victims_threat(&fight.aggressor), None);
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
        fight.shard.assert_sql(&format!(
            "UPDATE game_world_entity SET owner_guid = {CHARACTER} WHERE guid = {aggressor}"
        ));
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
