mod support;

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
