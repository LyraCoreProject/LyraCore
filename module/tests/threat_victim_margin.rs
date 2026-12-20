mod support;

use lyracore_package_delta::fixture_ids::TEST_WOLF_ENTRY;
use lyracore_package_delta::packed_spell_effect_id;
use lyracore_shared::constants::unit_flags::IN_COMBAT;
use lyracore_shared::spell::taxonomy::{
    A_CONTROL, A_FLAG, A_IMMUNITY, CAST_FLAG_ALWAYS_HIT, CAST_FLAG_IGNORE_RESISTANCES, E_DAMAGE,
    E_TAUNT, M_FEAR, M_ROOT, M_STUN, P_MECHANIC, P_SCHOOL_MASK, T_AREA_ENEMY, T_SELF,
    T_TARGET_ENEMY,
};
use support::{
    drawn_at_virtual_now, event_rows, fence_subscription, number, subscribe_with_fence, Standalone,
};

const VICTIM: &str = "1";
const CHALLENGER: &str = "5096010";
const SETTLE_TICKS: &str = "100";
const FAR_FUTURE_MS: u64 = 1_900_000_000_000;
const DEFENSIVE: u8 = 1;
const HUMAN: &str = "1";
const WARRIOR: &str = "1";
const FEAR: u32 = 5_113_301;
const CHARACTER_FACTION: u32 = 9_101;
const WOLF_FACTION: u32 = 9_102;
const PHYSICAL_IMMUNITY: u32 = 5_113_302;
const PHYSICAL: i32 = 1;
// SPELL_AURA_SCHOOL_IMMUNITY in the low byte of an immunity Aura's p1.
const SOURCE_SCHOOL_IMMUNITY: i32 = 39;
const EVADE_SPELL: u32 = 5_113_303;
const EVADING_CAST: u32 = 5_113_304;
const EVADING_CAST_TIME_MS: u32 = 10_000;
// AttackOutcome::wire in game_combat_event_live.hit_info, and vmangos SpellMissInfo in
// game_spell_cast_event_live.miss_info.
const HIT_INFO_EVADE: &str = "9";
const MISS_EVADE: &str = "6";
// vmangos SpellSchoolMask FROST, and the spell's range in yards.
const FROST: u32 = 0x10;
const EVADE_SPELL_RANGE_YD: u32 = 30;
const MOCKING_BLOW: u32 = 5_113_305;
const CHALLENGING_SHOUT: u32 = 5_113_306;
// Spell.dbc EffectApplyAuraName 11 SPELL_AURA_MOD_TAUNT, kept in an A_FLAG effect's p1.
const AURA_MOD_TAUNT: i32 = 11;
// Mocking Blow 694 and Challenging Shout 1161 hold their taunt Auras 6 s.
const TAUNT_AURA_MS: u32 = 6_000;
const CHALLENGING_SHOUT_RADIUS_YD: f32 = 10.0;
// 50 ms scheduler ticks: one second, then three more.
const ONE_SECOND: &str = "20";
const THREE_SECONDS: &str = "60";

// The newest test wolf, spawned at the victim's feet, too tough to die and defensive.
fn spawn_defensive_wolf(shard: &Standalone) -> String {
    shard.assert_call(
        "debug_spawn_at_feet",
        &[VICTIM, &TEST_WOLF_ENTRY.to_string(), "2"],
    );
    let wolf = shard
        .query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY}"
        ))
        .into_iter()
        .map(|row| number::<u64>(&row, "guid"))
        .max()
        .unwrap()
        .to_string();
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET simulation_indexed = true, health = 100000, \
         max_health = 100000 WHERE guid = {wolf}"
    ));
    shard.assert_sql(&format!(
        "DELETE FROM game_creature_ai_state WHERE creature_guid = {wolf}"
    ));
    shard.insert_row(
        "game_creature_ai_state",
        &[
            ("creature_guid", &wolf),
            ("engagement_id", &1),
            ("react_state", &DEFENSIVE),
        ],
    );
    wolf
}

struct Fight {
    shard: Standalone,
    wolf: String,
}

impl Fight {
    fn start(name: &str, challenger_distance: f32) -> Self {
        let mut shard = Standalone::start(name);
        shard.publish_module();
        shard.assert_call("claim_operator", &[]);
        shard.assert_call("install_guid_range", &["0"]);
        shard.assert_call("debug_spawn_player_entity", &[VICTIM]);
        shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
        shard.assert_sql("UPDATE game_world_entity SET godmode = true WHERE guid = 1");
        let wolf = spawn_defensive_wolf(&shard);
        let at = &shard.query_rows(&format!(
            "SELECT x, y, z, map_id FROM game_world_entity WHERE guid = {wolf}"
        ))[0];
        let [x, y, z] = ["x", "y", "z"].map(|axis| number::<f32>(at, axis));
        shard.assert_call(
            "debug_stage_meeting_stone_character",
            &[
                CHALLENGER,
                CHALLENGER,
                HUMAN,
                WARRIOR,
                "60",
                &at["map_id"],
                &(x + challenger_distance).to_string(),
                &y.to_string(),
                &z.to_string(),
            ],
        );
        shard.assert_sql(&format!(
            "UPDATE game_world_entity SET godmode = true WHERE guid = {CHALLENGER}"
        ));
        let fight = Self { shard, wolf };
        fight.set_threat(VICTIM, 1000);
        fight.settle();
        assert_eq!(
            fight.victim(),
            VICTIM,
            "the first threat source is the victim"
        );
        fight
    }

    fn set_threat(&self, source: &str, threat: i64) {
        let wolf = &self.wolf;
        let updated = self.shard.query_rows(&format!(
            "SELECT id FROM game_threat WHERE creature_guid = {wolf} AND source_guid = {source}"
        ));
        if updated.is_empty() {
            self.shard
                .assert_call("debug_add_threat", &[wolf, source, &threat.to_string()]);
        } else {
            self.shard.assert_sql(&format!(
                "UPDATE game_threat SET threat = {threat} \
                 WHERE creature_guid = {wolf} AND source_guid = {source}"
            ));
        }
    }

    fn settle(&self) {
        self.shard
            .assert_call("debug_advance_roll_batch", &[SETTLE_TICKS]);
    }

    fn victim(&self) -> String {
        let wolf = &self.wolf;
        self.shard.query_rows(&format!(
            "SELECT target_guid FROM game_melee_attack WHERE attacker_guid = {wolf}"
        ))[0]["target_guid"]
            .clone()
    }

    fn give_wolf_combat_reach(&self, combat_reach: f32) {
        let wolf = &self.shard.query_rows(&format!(
            "SELECT display_id, scale_x FROM game_world_entity WHERE guid = {}",
            self.wolf
        ))[0];
        let display_id: u32 = number(wolf, "display_id");
        let scale: f32 = number(wolf, "scale_x");
        self.shard.insert_row(
            "game_display_combat_reach",
            &[
                ("display_id", &display_id),
                ("combat_reach", &combat_reach),
                ("display_scale", &scale),
                ("bounding_radius", &0.389),
            ],
        );
    }

    fn befriend_wolf_to_characters(&self) {
        for (id, group, friend_group) in [(CHARACTER_FACTION, 1u32, 0u32), (WOLF_FACTION, 0, 1)] {
            self.shard.insert_row(
                "game_faction_template",
                &[
                    ("id", &id),
                    ("faction", &id),
                    ("faction_group", &group),
                    ("friend_group", &friend_group),
                ],
            );
        }
        self.shard.assert_sql(&format!(
            "UPDATE game_world_entity SET faction_template = {CHARACTER_FACTION} \
             WHERE guid = {VICTIM}"
        ));
        self.shard.assert_sql(&format!(
            "UPDATE game_world_entity SET faction_template = {WOLF_FACTION} WHERE guid = {}",
            self.wolf
        ));
    }

    fn entity(&self, guid: &str) -> support::Row {
        self.shard
            .query_rows(&format!(
                "SELECT unit_flags, health, max_health FROM game_world_entity WHERE guid = {guid}"
            ))
            .remove(0)
    }

    fn challenge(&self, threat: i64) -> String {
        self.set_threat(CHALLENGER, threat);
        self.settle();
        self.victim()
    }
}

// Unit::Attack delays OFF_ATTACK only when the target actually changes.
#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_dual_wielding_creature_restarts_only_the_off_hand_on_a_threat_switch() {
    use lyracore_package_delta::fixture_ids::FIXTURE_BLADE;
    let fight = Fight::start("threat-switch-hands", 3.0);
    let wolf = &fight.wolf;
    let guid = wolf.parse::<u64>().unwrap();
    fight.shard.assert_sql(&format!(
        "DELETE FROM game_encounter_equip WHERE creature_guid = {wolf}"
    ));
    fight.shard.insert_row(
        "game_encounter_equip",
        &[
            ("creature_guid", &guid),
            ("main_hand_item", &FIXTURE_BLADE),
            ("off_hand_item", &FIXTURE_BLADE),
        ],
    );
    // Keep both deadlines beyond the three settlement windows.
    let start = 1_800_000_005_000u64 as u32;
    fight.shard.assert_sql(&format!(
        "UPDATE game_world_entity SET base_attack_time_ms = 30000 WHERE guid = {wolf}"
    ));
    fight.shard.assert_sql(&format!("UPDATE game_melee_attack SET last_swing_ms = {start}, last_offhand_swing_ms = {start}, swing_interval_ms = 30000, offhand_swing_interval_ms = 30000 WHERE attacker_guid = {wolf}"));
    let hands = || {
        let rows = fight.shard.query_rows(&format!("SELECT last_swing_ms, last_offhand_swing_ms, swing_interval_ms, offhand_swing_interval_ms FROM game_melee_attack WHERE attacker_guid = {wolf}"));
        let row = &rows[0];
        assert_eq!(row["swing_interval_ms"], "30000");
        assert_eq!(row["offhand_swing_interval_ms"], "30000");
        assert_eq!(number::<u32>(row, "last_swing_ms"), start);
        number::<u32>(row, "last_offhand_swing_ms")
    };
    assert_eq!(fight.challenge(1090), VICTIM);
    assert_eq!(hands(), start);
    assert_eq!(fight.challenge(1110), CHALLENGER);
    let switched = hands();
    assert!((5000..=10000).contains(&switched.wrapping_sub(start)));
    fight.settle();
    assert_eq!(hands(), switched);
    assert_eq!(fight.victim(), CHALLENGER, "settled attack");

    // Unit::SelectHostileTarget still ranks challengers under a stun. It
    // cannot switch until the stun ends, even if a root remains.
    const STUN: u32 = 5_113_307;
    const ROOT: u32 = 5_113_308;
    // Same-name auras from one caster replace each other as spell ranks.
    for (id, name, mechanic, aura) in [
        (STUN, "Threat stun", M_STUN, 12),
        (ROOT, "Threat root", M_ROOT, 26),
    ] {
        fight.shard.insert_row(
            "game_spell",
            &[
                ("spell_id", &id),
                ("name", &name),
                ("school_mask", &32u8),
                ("range_yd", &30),
                ("is_negative", &true),
                ("duration_ms", &30000),
                (
                    "cast_flags",
                    &(CAST_FLAG_ALWAYS_HIT | CAST_FLAG_IGNORE_RESISTANCES),
                ),
            ],
        );
        fight.shard.insert_row(
            "game_spell_effect",
            &[
                ("id", &packed_spell_effect_id(id, 0)),
                ("spell_id", &id),
                ("kind", &A_CONTROL),
                ("target", &T_TARGET_ENEMY),
                ("p_0", &mechanic),
                ("p_0_kind", &P_MECHANIC),
                ("p_1", &aura),
            ],
        );
        fight.shard.assert_call(
            "debug_force_cast_at",
            &[CHALLENGER, &id.to_string(), &fight.wolf],
        );
        assert_eq!(fight.victim(), CHALLENGER, "after {name}");
    }
    let active = |id: u32| {
        fight
            .row(&format!(
                "SELECT spell_id FROM game_aura WHERE target_guid = {} AND spell_id = {id}",
                fight.wolf
            ))
            .len()
    };
    fight.set_threat(VICTIM, 4000);
    assert_eq!(fight.victim(), CHALLENGER, "before threat selection");
    fight.settle();
    assert_eq!(active(STUN), 1);
    assert_eq!(active(ROOT), 1);
    assert_eq!(
        fight.victim(),
        CHALLENGER,
        "stunned attack {:?}, auras {:?}, threat {:?}",
        fight.row(&format!(
            "SELECT * FROM game_melee_attack WHERE attacker_guid = {wolf}"
        )),
        fight.row(&format!(
            "SELECT * FROM game_aura WHERE target_guid = {wolf}"
        )),
        fight.row(&format!(
            "SELECT * FROM game_threat WHERE creature_guid = {wolf}"
        ))
    );

    fight
        .shard
        .assert_call("debug_shed_spell_auras", &[&fight.wolf, &STUN.to_string()]);
    fight.settle();
    assert_eq!(active(STUN), 0);
    assert_eq!(active(ROOT), 1);
    assert_eq!(fight.victim(), VICTIM);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_challenger_in_melee_reach_needs_more_than_110_percent_of_the_victims_threat() {
    let fight = Fight::start("threat-margin-melee", 3.0);
    assert_eq!(fight.challenge(1090), VICTIM, "109% does not switch");
    assert_eq!(
        fight.challenge(1100),
        VICTIM,
        "exactly 110% does not switch"
    );
    assert_eq!(fight.challenge(1110), CHALLENGER, "111% switches");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_challenger_outside_melee_reach_needs_more_than_130_percent_of_the_victims_threat() {
    let fight = Fight::start("threat-margin-range", 15.0);
    assert_eq!(
        fight.challenge(1290),
        VICTIM,
        "129% at range does not switch"
    );
    assert_eq!(
        fight.challenge(1300),
        VICTIM,
        "exactly 130% does not switch"
    );
    assert_eq!(fight.challenge(1310), CHALLENGER, "131% at range switches");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_large_creature_counts_a_challenger_in_its_own_melee_reach() {
    let fight = Fight::start("threat-margin-large-creature", 6.0);
    assert_eq!(
        fight.challenge(1110),
        VICTIM,
        "6 yd is outside a normal wolf's 5 yd reach"
    );
    fight.give_wolf_combat_reach(4.0);
    fight.settle();
    assert_eq!(
        fight.victim(),
        CHALLENGER,
        "4 + 1.5 + 4/3 yd reaches the challenger 6 yd away"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn the_margin_follows_the_victims_own_threat() {
    let fight = Fight::start("threat-margin-victim", 3.0);
    fight.set_threat(VICTIM, 1100);
    assert_eq!(fight.challenge(1200), VICTIM, "1200 is 109% of 1100");
    fight.set_threat(VICTIM, 1000);
    fight.settle();
    assert_eq!(fight.victim(), CHALLENGER, "1200 is 120% of 1000");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_taunt_lock_holds_the_victim_against_any_threat_and_ends_with_the_lock() {
    let fight = Fight::start("threat-margin-taunt", 3.0);
    fight.shard.insert_row(
        "game_taunt_lock",
        &[
            ("creature_guid", &fight.wolf.parse::<u64>().unwrap()),
            ("forced_target_guid", &1u64),
            ("forced_until_ms", &FAR_FUTURE_MS),
        ],
    );
    assert_eq!(fight.challenge(5000), VICTIM, "the lock pins the victim");
    fight.shard.assert_sql(&format!(
        "DELETE FROM game_taunt_lock WHERE creature_guid = {}",
        fight.wolf
    ));
    fight.settle();
    assert_eq!(fight.victim(), CHALLENGER, "without the lock 500% switches");
}

impl Fight {
    fn hostile_pet(&self) -> String {
        // Hostile targeting uses the pet owner's FFA PvP flag.
        for guid in [VICTIM, CHALLENGER] {
            self.shard.assert_sql(&format!(
                "UPDATE game_world_entity SET player_flags = {} WHERE guid = {guid}",
                lyracore_shared::constants::player_flags::FFA_PVP
            ));
        }
        let pet = spawn_defensive_wolf(&self.shard);
        self.shard.assert_sql(&format!(
            "UPDATE game_world_entity SET owner_guid = {VICTIM}, faction_template = {CHARACTER_FACTION} \
             WHERE guid = {pet}"
        ));
        pet
    }

    fn insert_taunt_aura(&self, spell_id: u32, target: u8) {
        self.shard.insert_row(
            "game_spell",
            &[
                ("spell_id", &spell_id),
                ("name", &format!("Taunt Aura fixture {spell_id}")),
                ("school_mask", &1u8),
                ("range_yd", &30),
                ("is_negative", &true),
                ("duration_ms", &TAUNT_AURA_MS),
                ("spell_level", &1),
                (
                    "cast_flags",
                    &(CAST_FLAG_ALWAYS_HIT | CAST_FLAG_IGNORE_RESISTANCES),
                ),
            ],
        );
        self.shard.insert_row(
            "game_spell_effect",
            &[
                ("id", &packed_spell_effect_id(spell_id, 0)),
                ("spell_id", &spell_id),
                ("kind", &A_FLAG),
                ("target", &target),
                ("p_1", &AURA_MOD_TAUNT),
                ("radius_yd", &CHALLENGING_SHOUT_RADIUS_YD),
            ],
        );
    }

    fn advance(&self, roll_batches: &str) {
        self.shard
            .assert_call("debug_advance_roll_batch", &[roll_batches]);
    }

    fn victim_of(&self, creature: &str) -> String {
        self.shard.query_rows(&format!(
            "SELECT target_guid FROM game_melee_attack WHERE attacker_guid = {creature}"
        ))[0]["target_guid"]
            .clone()
    }

    fn make_wolves_hostile(&self, wolves: &[&str]) {
        for (id, group, enemy_group) in [(CHARACTER_FACTION, 1u32, 2u32), (WOLF_FACTION, 2, 1)] {
            self.shard.insert_row(
                "game_faction_template",
                &[
                    ("id", &id),
                    ("faction", &id),
                    ("faction_group", &group),
                    ("friend_group", &group),
                    ("enemy_group", &enemy_group),
                ],
            );
        }
        let units = [(VICTIM, CHARACTER_FACTION), (CHALLENGER, CHARACTER_FACTION)]
            .into_iter()
            .chain(wolves.iter().map(|&wolf| (wolf, WOLF_FACTION)));
        for (guid, faction) in units {
            self.shard.assert_sql(&format!(
                "UPDATE game_world_entity SET faction_template = {faction} WHERE guid = {guid}"
            ));
        }
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn direct_taunt_copies_the_victim_even_below_the_highest_contender() {
    let fight = Fight::start("taunt-current-victim", 3.0);
    fight.set_threat(CHALLENGER, 1099);
    fight.settle();
    assert_eq!(fight.victim(), VICTIM);
    fight.insert_taunt_aura(MOCKING_BLOW, T_TARGET_ENEMY);
    fight.shard.assert_sql(&format!(
        "UPDATE game_spell_effect SET kind = {E_TAUNT}, p_1 = 0 WHERE spell_id = {MOCKING_BLOW}"
    ));
    fight.shard.assert_call(
        "debug_cast_at",
        &[CHALLENGER, &MOCKING_BLOW.to_string(), &fight.wolf],
    );
    fight.advance(ONE_SECOND);
    assert_eq!(fight.row(&format!("SELECT threat FROM game_threat WHERE creature_guid = {} AND source_guid = {CHALLENGER}", fight.wolf))[0]["threat"], "1000");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_taunt_aura_forces_the_creature_onto_its_caster_until_it_fades() {
    let fight = Fight::start("taunt-aura-mocking-blow", 3.0);
    fight.set_threat(CHALLENGER, 100);
    fight.settle();
    assert_eq!(fight.victim(), VICTIM, "10% of the victim's threat");
    fight.insert_taunt_aura(MOCKING_BLOW, T_TARGET_ENEMY);

    fight.shard.assert_call(
        "debug_cast_at",
        &[CHALLENGER, &MOCKING_BLOW.to_string(), &fight.wolf],
    );
    fight.advance(ONE_SECOND);
    assert_eq!(
        fight.victim(),
        CHALLENGER,
        "vmangos Unit::TauntApply turns the creature onto the taunter"
    );
    let threat = || {
        fight.row(&format!("SELECT threat FROM game_threat WHERE creature_guid = {} AND source_guid = {CHALLENGER}", fight.wolf))[0]["threat"].clone()
    };
    assert_eq!(threat(), "1000");
    fight
        .shard
        .assert_call("debug_add_threat", &[&fight.wolf, CHALLENGER, "50"]);
    fight.advance(THREE_SECONDS);
    assert_eq!(
        fight.victim(),
        CHALLENGER,
        "the taunter holds the creature while the Aura lasts"
    );

    fight.settle();
    assert_eq!(threat(), "150", "only the temporary increase fades");
    assert_eq!(
        fight.victim(),
        VICTIM,
        "when the Aura fades the creature returns to its highest threat"
    );
    assert!(
        fight
            .row(&format!(
                "SELECT creature_guid FROM game_taunt_lock WHERE creature_guid = {}",
                fight.wolf
            ))
            .is_empty(),
        "no victim is forced once the Aura fades"
    );

    // A live aura cannot force an invalid caster back through the ordinary
    // threat list. With no valid fallback, hold combat until the aura ends.
    fight.shard.assert_call(
        "debug_force_cast_at",
        &[CHALLENGER, &MOCKING_BLOW.to_string(), &fight.wolf],
    );
    fight.advance(ONE_SECOND);
    assert_eq!(fight.victim(), CHALLENGER);
    for guid in [CHALLENGER, VICTIM] {
        let flags = number::<u32>(&fight.entity(guid), "unit_flags")
            | lyracore_shared::constants::unit_flags::NOT_SELECTABLE;
        fight.shard.assert_sql(&format!(
            "UPDATE game_world_entity SET unit_flags = {flags} WHERE guid = {guid}"
        ));
        fight.advance(ONE_SECOND);
        if guid == CHALLENGER {
            assert_eq!(fight.victim(), VICTIM);
        } else {
            assert!(!fight.returning());
            assert!(!fight
                .row(&format!(
                    "SELECT id FROM game_threat WHERE creature_guid = {}",
                    fight.wolf
                ))
                .is_empty());
        }
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn an_area_taunt_aura_turns_every_enemy_around_its_caster() {
    let fight = Fight::start("taunt-aura-challenging-shout", 3.0);
    let idle = spawn_defensive_wolf(&fight.shard);
    fight.make_wolves_hostile(&[fight.wolf.as_str(), idle.as_str()]);
    fight.settle();
    assert_eq!(fight.victim(), VICTIM);
    assert!(
        fight
            .row(&format!(
                "SELECT target_guid FROM game_melee_attack WHERE attacker_guid = {idle}"
            ))
            .is_empty(),
        "the second wolf fights nobody"
    );
    fight.insert_taunt_aura(CHALLENGING_SHOUT, T_AREA_ENEMY);

    fight.shard.assert_call(
        "debug_cast_at",
        &[CHALLENGER, &CHALLENGING_SHOUT.to_string(), CHALLENGER],
    );
    fight.advance(ONE_SECOND);
    for wolf in [fight.wolf.as_str(), idle.as_str()] {
        assert_eq!(
            fight.victim_of(wolf),
            CHALLENGER,
            "every enemy in the shout's radius attacks the shouter"
        );
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn direct_threat_changes_a_wild_wolfs_threat_but_not_a_player_pets() {
    use lyracore_shared::spell::taxonomy::E_THREAT;
    let fight = Fight::start("direct-threat-pet", 3.0);
    fight.make_wolves_hostile(&[&fight.wolf]);
    let pet = fight.hostile_pet();
    fight.insert_taunt_aura(MOCKING_BLOW, T_TARGET_ENEMY);
    fight.shard.assert_sql(&format!(
        "UPDATE game_spell_effect SET kind = {E_THREAT}, p_1 = 0, base_points = 500 WHERE spell_id = {MOCKING_BLOW}"
    ));
    for target in [&fight.wolf, &pet] {
        fight.shard.assert_call(
            "debug_force_cast_at",
            &[CHALLENGER, &MOCKING_BLOW.to_string(), target],
        );
        let rows = fight.row(&format!("SELECT threat FROM game_threat WHERE creature_guid = {target} AND source_guid = {CHALLENGER}"));
        let threat = rows.first().map_or(0, |r| number::<i64>(r, "threat"));
        assert_eq!(threat, if target == &pet { 0 } else { 500 });
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_taunt_aura_leaves_a_characters_pet_on_its_own_target() {
    let fight = Fight::start("taunt-aura-pet", 3.0);
    fight.make_wolves_hostile(&[&fight.wolf]);
    let pet = fight.hostile_pet();
    // A harmful Aura adds its caster at zero threat, enough to attract an idle wolf.
    fight
        .shard
        .assert_call("debug_add_threat", &[&pet, &fight.wolf, "1000"]);
    fight
        .shard
        .assert_call("debug_engage", &[VICTIM, &fight.wolf]);
    // Pet assistance and threat selection run on four-second Sense ticks.
    fight.settle();
    assert_eq!(fight.victim_of(&pet), fight.wolf);
    fight.insert_taunt_aura(MOCKING_BLOW, T_TARGET_ENEMY);

    fight.shard.assert_call(
        "debug_cast_at",
        &[CHALLENGER, &MOCKING_BLOW.to_string(), &pet],
    );
    fight.settle();
    assert!(
        !fight
            .row(&format!(
                "SELECT id FROM game_aura WHERE target_guid = {pet} AND spell_id = {MOCKING_BLOW}"
            ))
            .is_empty(),
        "the taunt Aura lands on the pet"
    );
    assert!(
        fight
            .row(&format!(
                "SELECT creature_guid FROM game_taunt_lock WHERE creature_guid = {pet}"
            ))
            .is_empty(),
        "vmangos Unit::CanHaveThreatList: a Character's pet keeps no threat list to taunt"
    );
    assert_eq!(fight.victim_of(&pet), fight.wolf);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_creature_turns_from_its_feared_victim_to_a_free_source() {
    let fight = Fight::start("threat-priority-fear", 3.0);
    fight.set_threat(CHALLENGER, 100);
    fight.settle();
    assert_eq!(fight.victim(), VICTIM, "10% of the victim's threat");

    fight.shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &FEAR),
            ("name", &"Fear fixture"),
            ("school_mask", &32u8),
            ("range_yd", &30),
            ("is_negative", &true),
            ("duration_ms", &600_000),
            ("spell_level", &1),
            ("cast_flags", &CAST_FLAG_IGNORE_RESISTANCES),
        ],
    );
    fight.shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(FEAR, 0)),
            ("spell_id", &FEAR),
            ("kind", &A_CONTROL),
            ("target", &T_TARGET_ENEMY),
            ("p_0", &M_FEAR),
            ("p_0_kind", &P_MECHANIC),
        ],
    );
    fight
        .shard
        .assert_call("debug_cast_at", &[&fight.wolf, &FEAR.to_string(), VICTIM]);
    fight.settle();
    assert_eq!(
        fight.victim(),
        CHALLENGER,
        "a feared victim is low priority"
    );

    fight
        .shard
        .assert_call("debug_shed_spell_auras", &[VICTIM, &FEAR.to_string()]);
    fight.settle();
    assert_eq!(
        fight.victim(),
        VICTIM,
        "the fear ends and the margin returns"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_creature_whose_only_source_turns_friendly_evades_with_full_health() {
    let fight = Fight::start("threat-evade-friendly", 3.0);
    fight.shard.assert_sql(&format!(
        "UPDATE game_world_entity SET health = 50000 WHERE guid = {}",
        fight.wolf
    ));
    fight.befriend_wolf_to_characters();
    fight.settle();

    let wolf = fight.entity(&fight.wolf);
    assert!(
        fight
            .shard
            .query_rows(&format!(
                "SELECT id FROM game_threat WHERE creature_guid = {}",
                fight.wolf
            ))
            .is_empty(),
        "the wolf cleared its threat"
    );
    assert!(
        fight
            .shard
            .query_rows(&format!(
                "SELECT target_guid FROM game_melee_attack WHERE attacker_guid = {}",
                fight.wolf
            ))
            .is_empty(),
        "the wolf stopped attacking"
    );
    assert_eq!(number::<u32>(&wolf, "unit_flags") & IN_COMBAT, 0);
    assert_eq!(wolf["health"], wolf["max_health"]);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_creature_that_evades_stops_the_cast_it_began() {
    let fight = Fight::start("threat-evade-cast", 3.0);
    let wolf = &fight.wolf;
    fight.shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &EVADING_CAST),
            ("name", &"Evading cast fixture"),
            ("school_mask", &FROST),
            ("range_yd", &EVADE_SPELL_RANGE_YD),
            ("is_negative", &true),
            ("cast_flags", &CAST_FLAG_IGNORE_RESISTANCES),
            ("cast_time_ms", &EVADING_CAST_TIME_MS),
        ],
    );
    fight.shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(EVADING_CAST, 0)),
            ("spell_id", &EVADING_CAST),
            ("kind", &E_DAMAGE),
            ("base_points", &50),
            ("target", &T_TARGET_ENEMY),
        ],
    );
    fight.shard.assert_call(
        "debug_begin_cast",
        &[wolf, &EVADING_CAST.to_string(), VICTIM],
    );
    let casting = format!("SELECT spell_id FROM game_pending_cast WHERE caster_guid = {wolf}");
    assert!(
        !fight.shard.query_rows(&casting).is_empty(),
        "the wolf is mid-cast"
    );

    fight.befriend_wolf_to_characters();
    fight.settle();

    assert!(
        fight
            .shard
            .query_rows(&format!(
                "SELECT target_guid FROM game_melee_attack WHERE attacker_guid = {wolf}"
            ))
            .is_empty(),
        "the wolf evaded"
    );
    assert!(
        fight.shard.query_rows(&casting).is_empty(),
        "the evade interrupted the cast"
    );
}

impl Fight {
    fn row(&self, query: &str) -> Vec<support::Row> {
        self.shard.query_rows(query)
    }

    fn make_wolf_hostile_again(&self) {
        for (id, group, friend_group, enemy_group) in [
            (CHARACTER_FACTION, 1u32, 1u32, 2u32),
            (WOLF_FACTION, 2, 2, 1),
        ] {
            self.shard.assert_sql(&format!(
                "UPDATE game_faction_template SET faction_group = {group}, \
                 friend_group = {friend_group}, enemy_group = {enemy_group} WHERE id = {id}"
            ));
        }
    }

    fn returning(&self) -> bool {
        !self
            .row(&format!(
                "SELECT creature_guid FROM game_creature_ai_returning_home \
                 WHERE creature_guid = {}",
                self.wolf
            ))
            .is_empty()
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_creature_returning_home_evades_damage_swings_and_spells() {
    let fight = Fight::start("threat-evade-returning", 3.0);
    let wolf = &fight.wolf;
    let spawn = fight.row(&format!(
        "SELECT x FROM game_creature_spawn WHERE guid = {wolf}"
    ));
    let home_x = number::<f32>(&spawn[0], "x") - 2000.0;
    fight.shard.assert_sql(&format!(
        "UPDATE game_creature_spawn SET x = {home_x} WHERE guid = {wolf}"
    ));
    fight.shard.assert_sql(&format!(
        "UPDATE game_world_entity SET health = 50000 WHERE guid = {wolf}"
    ));
    fight.befriend_wolf_to_characters();
    fight.settle();
    assert!(
        fight.returning(),
        "the wolf evaded and walks to its far home"
    );
    let max_health = fight.entity(wolf)["max_health"].clone();
    assert_eq!(
        fight.entity(wolf)["health"],
        max_health,
        "the evade healed it"
    );

    fight.make_wolf_hostile_again();
    fight.shard.assert_sql(&format!(
        "DELETE FROM game_creature_quest_tap WHERE creature_guid = {wolf}"
    ));
    let tapped =
        format!("SELECT creature_guid FROM game_creature_quest_tap WHERE creature_guid = {wolf}");
    assert!(fight.row(&tapped).is_empty(), "no Loot Tag before the hit");

    fight.shard.assert_call(
        "debug_spawn_at_feet",
        &[VICTIM, &TEST_WOLF_ENTRY.to_string(), "2"],
    );
    let control = fight
        .row(&format!(
            "SELECT guid FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY}"
        ))
        .iter()
        .map(|row| number::<u64>(row, "guid"))
        .max()
        .unwrap()
        .to_string();
    assert_ne!(&control, wolf, "the control wolf is a second creature");
    fight.shard.assert_sql(&format!(
        "UPDATE game_world_entity SET faction_template = {WOLF_FACTION}, health = 100000, \
         max_health = 100000 WHERE guid = {control}"
    ));
    fight
        .shard
        .assert_call("debug_apply_damage", &[&control, "500", VICTIM]);
    assert!(
        number::<u32>(&fight.entity(&control), "health") < 100_000,
        "a hostile wolf that is not returning takes the damage"
    );

    fight
        .shard
        .assert_call("debug_apply_damage", &[wolf, "500", VICTIM]);
    let after = fight.entity(wolf);
    assert_eq!(
        after["health"], max_health,
        "the returning wolf took no damage"
    );
    assert_eq!(number::<u32>(&after, "unit_flags") & IN_COMBAT, 0);
    assert!(fight
        .row(&format!(
            "SELECT id FROM game_threat WHERE creature_guid = {wolf}"
        ))
        .is_empty());
    assert!(
        fight.row(&tapped).is_empty(),
        "no Loot Tag from an evaded hit"
    );
    assert!(fight.returning());

    let at = &fight.row(&format!(
        "SELECT map_id FROM game_world_entity WHERE guid = {wolf}"
    ))[0];
    let (x, y, z) = drawn_at_virtual_now(&fight.shard, wolf);
    fight.shard.assert_call(
        "debug_teleport",
        &[
            VICTIM,
            &at["map_id"],
            &(x + 1.0).to_string(),
            &y.to_string(),
            &z.to_string(),
            &std::f32::consts::PI.to_string(),
        ],
    );
    let swings = subscribe_with_fence(&fight.shard, &["SELECT * FROM game_combat_event_live"]);
    fight.shard.assert_call("debug_engage", &[VICTIM, wolf]);
    fight.shard.assert_call("debug_advance_roll_batch", &["10"]);
    fence_subscription(&fight.shard, &swings);
    let swings: Vec<_> = event_rows(&swings, "game_combat_event_live")
        .into_iter()
        .filter(|row| row["attacker_guid"] == VICTIM && row["target_guid"] == *wolf)
        .collect();
    assert!(
        !swings.is_empty(),
        "the swing at the returning wolf is reported"
    );
    assert!(
        swings
            .iter()
            .all(|row| row["hit_info"] == HIT_INFO_EVADE && row["damage"] == "0"),
        "every swing evades: {swings:?}"
    );

    fight.shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &EVADE_SPELL),
            ("name", &"Evade fixture"),
            ("school_mask", &FROST),
            ("range_yd", &EVADE_SPELL_RANGE_YD),
            ("is_negative", &true),
            ("cast_flags", &CAST_FLAG_IGNORE_RESISTANCES),
        ],
    );
    fight.shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(EVADE_SPELL, 0)),
            ("spell_id", &EVADE_SPELL),
            ("kind", &E_DAMAGE),
            ("base_points", &50),
            ("target", &T_TARGET_ENEMY),
        ],
    );
    let casts = subscribe_with_fence(
        &fight.shard,
        &[&format!(
            "SELECT * FROM game_spell_cast_event_live WHERE spell_id = {EVADE_SPELL} AND kind = 2"
        )],
    );
    fight
        .shard
        .assert_call("debug_cast_at", &[VICTIM, &EVADE_SPELL.to_string(), wolf]);
    fight
        .shard
        .assert_call("debug_advance_virtual_clock", &["50000"]);
    fence_subscription(&fight.shard, &casts);
    let go = event_rows(&casts, "game_spell_cast_event_live")
        .pop()
        .expect("the cast reports its GO");
    assert_eq!(go["miss_info"], MISS_EVADE);
    assert_eq!(fight.entity(wolf)["health"], max_health);
    assert!(fight.returning());
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_creature_turns_from_a_victim_immune_to_its_melee_to_a_free_source() {
    let fight = Fight::start("threat-priority-physical-immunity", 3.0);
    fight.set_threat(CHALLENGER, 100);
    fight.settle();
    assert_eq!(fight.victim(), VICTIM, "10% of the victim's threat");

    fight.shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &PHYSICAL_IMMUNITY),
            ("name", &"Physical immunity fixture"),
            ("school_mask", &2u8),
            ("duration_ms", &600_000),
            ("spell_level", &1),
        ],
    );
    fight.shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(PHYSICAL_IMMUNITY, 0)),
            ("spell_id", &PHYSICAL_IMMUNITY),
            ("kind", &A_IMMUNITY),
            ("target", &T_SELF),
            ("p_0", &PHYSICAL),
            ("p_0_kind", &P_SCHOOL_MASK),
            ("p_1", &SOURCE_SCHOOL_IMMUNITY),
        ],
    );
    fight.shard.assert_call(
        "debug_force_cast_at",
        &[VICTIM, &PHYSICAL_IMMUNITY.to_string(), VICTIM],
    );
    fight.settle();
    assert_eq!(
        fight.victim(),
        CHALLENGER,
        "a victim immune to physical damage is low priority"
    );

    fight.shard.assert_call(
        "debug_shed_spell_auras",
        &[VICTIM, &PHYSICAL_IMMUNITY.to_string()],
    );
    fight.settle();
    assert_eq!(
        fight.victim(),
        VICTIM,
        "the immunity ends and the margin returns"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn direct_threat_does_not_restore_a_dead_caster_to_the_threat_list_at_impact() {
    use lyracore_shared::spell::taxonomy::E_THREAT;
    let fight = Fight::start("threat-dead-caster", 10.0);
    fight.make_wolves_hostile(&[&fight.wolf]);
    fight.insert_taunt_aura(MOCKING_BLOW, T_TARGET_ENEMY);
    fight.shard.assert_sql(&format!("UPDATE game_spell_effect SET kind = {E_THREAT}, p_1 = 0, base_points = 500 WHERE spell_id = {MOCKING_BLOW}"));
    fight.shard.assert_sql(&format!(
        "UPDATE game_spell SET speed_yps = 20.0 WHERE spell_id = {MOCKING_BLOW}"
    ));
    fight.shard.assert_call(
        "debug_force_cast_at",
        &[CHALLENGER, &MOCKING_BLOW.to_string(), &fight.wolf],
    );
    let pending = || {
        fight.row(&format!(
            "SELECT scheduled_id FROM game_pending_spell_impact WHERE spell_id = {MOCKING_BLOW}"
        ))
    };
    assert_eq!(pending().len(), 1);
    fight
        .shard
        .assert_call("debug_set_health", &[CHALLENGER, "0"]);
    assert_eq!(
        pending().len(),
        1,
        "death leaves launched missiles in flight"
    );
    fight.advance("25");
    assert!(pending().is_empty());
    assert!(fight.row(&format!("SELECT threat FROM game_threat WHERE creature_guid = {} AND source_guid = {CHALLENGER} AND threat > 0",fight.wolf)).is_empty());
}
