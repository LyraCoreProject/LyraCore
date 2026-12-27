// Learned passives against vmangos d9173eca Player::AddSpell, IsNeedCastPassiveLikeSpellAtLearn
// and Player::_LoadSpells.
mod support;

use lyracore_package_delta::{
    packed_class_level_id, packed_race_class_level_id, packed_spell_effect_id,
};
use lyracore_shared::spell::taxonomy::{
    A_INERT, A_MOD_HEALTH_POWER, A_MOD_STAT, SPELL_ATTR_PASSIVE, STAT_STA, T_SELF,
};
use serde_json::json;
use support::{number, ReducerConnection, Row, Standalone};

const PLAYER: u64 = 1;
const KEPT: u32 = 5_125_001;
const LOST: u32 = 5_125_002;
const ACTIVE: u32 = 5_125_003;
const EARLIER: u32 = 5_125_004;
const LATER: u32 = 5_125_005;
const TALENT_RANK: u32 = 5_125_006;
const TALENT: u32 = 5_125_007;
const TALENT_POINTS: i32 = 5;

fn seed_spell(shard: &Standalone, spell: u32, attributes: u32, base_points: i32) {
    let duration_ms: u32 = if attributes & SPELL_ATTR_PASSIVE != 0 {
        0
    } else {
        600_000
    };
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &spell),
            ("name", &format!("Passive fixture {spell}")),
            ("attributes", &attributes),
            ("duration_ms", &duration_ms),
            ("gcd_ms", &0),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(spell, 0)),
            ("spell_id", &spell),
            ("effect_index", &0u8),
            ("kind", &A_INERT),
            ("base_points", &base_points),
            ("target", &T_SELF),
        ],
    );
}

/// A passive whose one effect has the columns in `effect`.
fn seed_passive(shard: &Standalone, spell: u32, points: i32, effect: &str) {
    seed_spell(shard, spell, SPELL_ATTR_PASSIVE, points);
    shard.assert_sql(&format!(
        "UPDATE game_spell_effect SET {effect} WHERE spell_id = {spell}"
    ));
}

fn stamina_effect() -> String {
    format!("kind = {A_MOD_STAT}, p_0 = {STAT_STA}")
}

/// A talent outside every tab, which stacks the spell with its own id once per rank.
fn seed_talent(shard: &Standalone, talent: u32, max_rank: u8) {
    shard.insert_row(
        "game_talent",
        &[
            ("talent_id", &talent),
            ("name", &"Talent fixture"),
            ("max_rank", &max_rank),
            ("spell_id", &talent),
        ],
    );
}

fn fresh_shard(name: &str) -> Standalone {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard
}

fn stage(name: &str) -> Standalone {
    let shard = fresh_shard(name);
    shard.assert_call("debug_spawn_player_entity", &[&PLAYER.to_string()]);
    shard
}

fn enter_world(shard: &Standalone) -> ReducerConnection {
    let mut wire = shard.connect_reducers(&["SELECT * FROM game_native_packet"]);
    wire.call("native_world_open", json!([42])).unwrap();
    wire.call("debug_native_enter_world", json!([PLAYER]))
        .unwrap();
    wire
}

fn learn(shard: &Standalone, spell: u32) {
    shard.assert_call(
        "debug_learn_spell",
        &[&PLAYER.to_string(), &spell.to_string()],
    );
}

fn shed(shard: &Standalone, spell: u32) {
    shard.assert_call(
        "debug_shed_spell_auras",
        &[&PLAYER.to_string(), &spell.to_string()],
    );
}

fn aura_amounts(shard: &Standalone, spell: u32) -> Vec<i32> {
    shard
        .query_rows(&format!(
            "SELECT amount FROM game_aura WHERE target_guid = {PLAYER} AND spell_id = {spell}"
        ))
        .iter()
        .map(|row| number(row, "amount"))
        .collect()
}

fn aura_count(shard: &Standalone, spell: u32) -> usize {
    aura_amounts(shard, spell).len()
}

/// A level 20 Tauren Warrior with 469 health before any bonus, who has not entered the world.
fn tauren_warrior(name: &str) -> Standalone {
    let shard = fresh_shard(name);
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    // Keep the seeded home valid after changing race. Only Humans have a fallback start here.
    shard.insert_row(
        "game_map",
        &[("id", &0), ("map_type", &0), ("name", &"Eastern Kingdoms")],
    );
    shard.assert_sql("UPDATE game_character SET race = 6, class = 1 WHERE guid = 1");
    shard.assert_call("debug_set_level", &["1", "20"]);
    shard.insert_row(
        "game_class_level_stats",
        &[
            ("class_level", &(packed_class_level_id(1, 20) as u32)),
            ("class", &1),
            ("level", &20),
            ("base_health", &199),
        ],
    );
    shard.insert_row(
        "game_level_stats",
        &[
            (
                "race_class_level",
                &(packed_race_class_level_id(6, 1, 20) as u32),
            ),
            ("race", &6),
            ("class", &1),
            ("level", &20),
            ("stamina", &45),
        ],
    );
    shard
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn endurance_grants_full_health_on_entry_and_preserves_the_injured_fraction_when_removed() {
    const ENDURANCE: u32 = 20550;
    let shard = tauren_warrior("starting-endurance");
    seed_spell(&shard, ENDURANCE, SPELL_ATTR_PASSIVE, 5);
    shard.insert_row(
        "game_createinfo_spell",
        &[
            ("id", &ENDURANCE),
            ("race", &6),
            ("class", &1),
            ("spell_id", &ENDURANCE),
        ],
    );

    let _wire = enter_world(&shard);
    let health = || -> (u32, u32) {
        let rows =
            shard.query_rows("SELECT health, max_health FROM game_world_entity WHERE guid = 1");
        (number(&rows[0], "health"), number(&rows[0], "max_health"))
    };
    assert_eq!(aura_amounts(&shard, ENDURANCE), [5]);
    assert_eq!(health(), (492, 492));
    shard.assert_call("debug_set_level", &["1", "20"]);
    assert_eq!(health(), (492, 492));
    shard.assert_call("debug_set_health", &["1", "246"]);
    shed(&shard, ENDURANCE);
    assert_eq!(health(), (234, 469));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_learned_passive_gives_its_aura_once_and_world_entry_gives_back_a_missing_one() {
    let shard = stage("trained-passive-learn");
    seed_spell(&shard, KEPT, SPELL_ATTR_PASSIVE, 0);
    seed_spell(&shard, LOST, SPELL_ATTR_PASSIVE, 0);
    seed_spell(&shard, ACTIVE, 0, 0);
    for spell in [KEPT, LOST, ACTIVE, KEPT] {
        learn(&shard, spell);
    }
    assert_eq!(
        [
            aura_count(&shard, KEPT),
            aura_count(&shard, LOST),
            aura_count(&shard, ACTIVE)
        ],
        [1, 1, 0],
        "vmangos Player::AddSpell casts a learned passive, once, and no other spell"
    );

    // A Character that learned LOST before learning cast its passive holds no Aura of it.
    shed(&shard, LOST);
    let _wire = enter_world(&shard);
    assert_eq!(
        [
            aura_count(&shard, KEPT),
            aura_count(&shard, LOST),
            aura_count(&shard, ACTIVE)
        ],
        [1, 1, 0],
        "vmangos _LoadSpells casts each known passive through AddSpell"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_later_passive_rank_ends_the_earlier_ranks_aura_and_world_entry_gives_only_its_own() {
    let shard = stage("trained-passive-ranks");
    seed_spell(&shard, EARLIER, SPELL_ATTR_PASSIVE, 0);
    seed_spell(&shard, LATER, SPELL_ATTR_PASSIVE, 0);
    shard.insert_row(
        "game_spell_book_successor",
        &[("spell_id", &EARLIER), ("successor_spell_id", &LATER)],
    );
    learn(&shard, EARLIER);
    assert_eq!(aura_count(&shard, EARLIER), 1);

    learn(&shard, LATER);
    assert_eq!(
        [aura_count(&shard, EARLIER), aura_count(&shard, LATER)],
        [0, 1],
        "vmangos RemoveNoStackAurasDueToAuraHolder keeps only the stronger rank"
    );

    shed(&shard, LATER);
    let _wire = enter_world(&shard);
    assert_eq!(
        [aura_count(&shard, EARLIER), aura_count(&shard, LATER)],
        [0, 1],
        "world entry casts the rank the book shows, not the rank it retired"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_talent_rank_keeps_its_own_aura_through_world_entry() {
    let shard = stage("trained-passive-talent");
    shard.assert_call("debug_set_level", &[&PLAYER.to_string(), "60"]);
    seed_spell(&shard, TALENT_RANK, SPELL_ATTR_PASSIVE, TALENT_POINTS);
    // A tab 0 talent stacks its one spell once per rank.
    shard.insert_row(
        "game_talent",
        &[
            ("talent_id", &TALENT),
            ("name", &"Passive talent fixture"),
            ("max_rank", &2),
            ("spell_id", &TALENT_RANK),
        ],
    );
    for _ in 0..2 {
        shard.assert_call(
            "debug_learn_talent",
            &[&PLAYER.to_string(), &TALENT.to_string()],
        );
    }
    assert_eq!(aura_amounts(&shard, TALENT_RANK), [2 * TALENT_POINTS]);

    let _wire = enter_world(&shard);
    assert_eq!(
        aura_amounts(&shard, TALENT_RANK),
        [2 * TALENT_POINTS],
        "the talent places its rank's Aura; world entry casts no rank 1 copy over it"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn world_entry_keeps_the_health_and_the_whole_sheet_that_talents_give() {
    const HEALTH_TALENT: u32 = 5_125_008;
    const STAMINA_TALENT: u32 = 5_125_009;
    const MOD_INCREASE_HEALTH: u32 = 34;
    let shard = tauren_warrior("talent-health-entry");
    let health_effect = format!("kind = {A_MOD_HEALTH_POWER}, p_1 = {MOD_INCREASE_HEALTH}");
    seed_passive(&shard, HEALTH_TALENT, 100, &health_effect);
    seed_passive(&shard, STAMINA_TALENT, 10, &stamina_effect());
    seed_talent(&shard, HEALTH_TALENT, 2);
    seed_talent(&shard, STAMINA_TALENT, 1);
    let unit = || {
        shard
            .query_rows("SELECT * FROM game_world_entity WHERE guid = 1")
            .remove(0)
    };
    let health =
        |unit: &Row| -> (u32, u32) { (number(unit, "health"), number(unit, "max_health")) };
    let sheet = |unit: &Row| -> Row {
        let columns = unit.iter().filter(|(name, _)| name.starts_with("sheet_"));
        columns.map(|(n, v)| (n.clone(), v.clone())).collect()
    };

    let wire = enter_world(&shard);
    assert_eq!(health(&unit()), (469, 469));
    for talent in [HEALTH_TALENT, HEALTH_TALENT, STAMINA_TALENT] {
        shard.assert_call("debug_learn_talent", &["1", &talent.to_string()]);
    }
    shard.assert_call("debug_set_health", &["1", "769"]);
    let learned = unit();
    assert_eq!(health(&learned), (769, 769));
    assert_eq!(number::<i32>(&learned, "sheet_sta_bonus"), 10);

    drop(wire);
    let _wire = enter_world(&shard);
    let entered = unit();
    assert_eq!(health(&entered), (769, 769));
    assert_eq!(sheet(&entered), sheet(&learned));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn world_entry_computes_the_sheet_once_for_all_talents_and_known_passives() {
    const TALENTS: [u32; 2] = [5_125_010, 5_125_011];
    const PASSIVES: [u32; 2] = [5_125_012, 5_125_013];
    let shard = stage("entry-sheet-count");
    shard.assert_call("debug_set_level", &["1", "60"]);
    let computed = || -> u32 {
        shard.assert_call("debug_count_entry_sheets", &["1"]);
        let logs = String::from_utf8_lossy(&shard.module_logs(20).stdout).into_owned();
        let (_, count) = logs
            .rsplit_once("sheet computations: ")
            .expect("the entry logs its count");
        let digits: String = count.chars().take_while(char::is_ascii_digit).collect();
        digits.parse().unwrap()
    };
    // The first entry also grants the skills of the level.
    computed();
    let bare = computed();

    for spell in TALENTS.into_iter().chain(PASSIVES) {
        seed_passive(&shard, spell, 10, &stamina_effect());
    }
    for talent in TALENTS {
        seed_talent(&shard, talent, 1);
        shard.assert_call("debug_learn_talent", &["1", &talent.to_string()]);
    }
    for passive in PASSIVES {
        learn(&shard, passive);
    }
    for spell in TALENTS.into_iter().chain(PASSIVES) {
        shed(&shard, spell);
    }
    assert_eq!(computed(), bare + 1);
    for spell in TALENTS.into_iter().chain(PASSIVES) {
        assert_eq!(aura_amounts(&shard, spell), [10]);
    }
}

// The vanilla CMSG_LEARN_TALENT decoder requires a Talent enum member.
const ACTIVE_TALENT: u32 = 158;

fn offer_active_talent(shard: &Standalone) {
    shard.assert_call("debug_set_level", &["1", "60"]);
    seed_spell(shard, ACTIVE, 0, TALENT_POINTS);
    shard.insert_row(
        "game_talent_tab",
        &[
            ("tab_id", &81u32),
            ("name", &"Warrior"),
            ("class_mask", &1u32),
            ("race_mask", &0u32),
            ("order_index", &0u8),
        ],
    );
    shard.insert_row(
        "game_talent",
        &[
            ("talent_id", &ACTIVE_TALENT),
            ("tab_id", &81u32),
            ("name", &"Active talent fixture"),
            ("max_rank", &1),
            ("spell_id", &ACTIVE),
        ],
    );
}

fn knows(shard: &Standalone, spell: u32) -> bool {
    let query = format!(
        "SELECT spell_id FROM game_player_spell WHERE character_guid = 1 AND spell_id = {spell}"
    );
    !shard.query_rows(&query).is_empty()
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn learning_an_active_talent_and_entering_the_world_do_not_cast_it() {
    let shard = stage("active-talent");
    offer_active_talent(&shard);
    shard.assert_call("debug_learn_talent", &["1", &ACTIVE_TALENT.to_string()]);
    assert!(knows(&shard, ACTIVE));
    assert_eq!(aura_count(&shard, ACTIVE), 0);
    let _wire = enter_world(&shard);
    assert_eq!(aura_count(&shard, ACTIVE), 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_paid_reset_removes_the_triggered_aura_but_keeps_its_independent_spell() {
    use lyracore_package_delta::fixture_ids::PROFESSION_TRAINER_ENTRY;

    let shard = fresh_shard("reset-talent-trigger");
    shard.assert_call("debug_seed_scenario_fixtures", &[]);
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    offer_active_talent(&shard);
    shard.assert_call("debug_set_money", &["1", "1000000"]);
    shard.assert_call(
        "debug_spawn_at_feet",
        &["1", &PROFESSION_TRAINER_ENTRY.to_string(), "2"],
    );
    // The seed already placed spawn 1 outside interaction range. The
    // trainer created by debug_spawn_at_feet has the next low GUID.
    let npc = lyracore_package_delta::packed_creature_spawn_guid(PROFESSION_TRAINER_ENTRY, 2);
    seed_spell(&shard, KEPT, SPELL_ATTR_PASSIVE, 0);
    shard.assert_sql(&format!(
        "UPDATE game_spell_effect SET trigger_spell = {KEPT} WHERE spell_id = {ACTIVE}"
    ));
    let mut wire = enter_world(&shard);
    let request = [ACTIVE_TALENT.to_le_bytes(), 0u32.to_le_bytes()].concat();
    wire.call("native_world_receive", json!([0x0251u16, request]))
        .unwrap();
    assert!(knows(&shard, ACTIVE));
    assert_eq!(aura_count(&shard, ACTIVE), 0);
    learn(&shard, KEPT);
    assert_eq!(aura_count(&shard, KEPT), 1);
    wire.call(
        "native_world_receive",
        json!([0x02AAu16, npc.to_le_bytes()]),
    )
    .unwrap();
    assert_eq!(aura_count(&shard, KEPT), 0);
    assert!(!knows(&shard, ACTIVE));
    assert!(knows(&shard, KEPT));
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn player_pool_auras_scale_the_flat_bonus_and_preserve_the_injured_fraction() {
    let shard = stage("player-pool-auras");
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    shard.insert_row(
        "game_class_level_stats",
        &[
            ("class_level", &(packed_class_level_id(8, 20) as u32)),
            ("class", &8),
            ("level", &20),
            ("base_health", &980),
            ("base_mana", &980),
        ],
    );
    shard.insert_row(
        "game_level_stats",
        &[
            (
                "race_class_level",
                &(packed_race_class_level_id(1, 8, 20) as u32),
            ),
            ("race", &1),
            ("class", &8),
            ("level", &20),
            ("stamina", &20),
            ("intellect", &20),
        ],
    );
    shard.assert_sql("UPDATE game_world_entity SET unit_bytes_0 = 2049, level = 20, stamina = 20, intellect = 20, health = 500, max_health = 1000, power = 400, max_power = 1000 WHERE guid = 1");
    let cast = |spell: u32, source: i32, amount: i32| {
        seed_spell(&shard, spell, 0, amount);
        shard.assert_sql(&format!("UPDATE game_spell_effect SET kind = {A_MOD_HEALTH_POWER}, p1 = {source} WHERE spell_id = {spell}"));
        shard.assert_call("debug_force_cast", &["1", &spell.to_string()]);
    };
    let pools = || {
        let row = &shard.query_rows(
            "SELECT health, max_health, power, max_power FROM game_world_entity WHERE guid = 1",
        )[0];
        ["health", "max_health", "power", "max_power"].map(|key| number::<u32>(row, key))
    };
    cast(17626, 34, 250);
    assert_eq!(pools(), [500, 1250, 400, 1000]);
    cast(19255, 133, 20);
    assert_eq!(pools(), [600, 1500, 400, 1000]);
    shed(&shard, 19255);
    shed(&shard, 17626);
    cast(17627, 35, 200);
    assert_eq!(pools(), [500, 1000, 600, 1200]);
    cast(12500, 132, 25);
    assert_eq!(pools(), [500, 1000, 750, 1500]);
    shed(&shard, 12500);
    shed(&shard, 17627);
    assert_eq!(pools(), [500, 1000, 400, 1000]);
    cast(1178, 34, 101);
    assert_eq!(pools(), [551, 1101, 400, 1000]);
}
