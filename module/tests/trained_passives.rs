// Learned passives against vmangos d9173eca Player::AddSpell, IsNeedCastPassiveLikeSpellAtLearn
// and Player::_LoadSpells.
mod support;

use lyracore_package_delta::packed_spell_effect_id;
use lyracore_shared::spell::taxonomy::{A_INERT, SPELL_ATTR_PASSIVE, T_SELF};
use serde_json::json;
use support::{number, ReducerConnection, Standalone};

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

fn stage(name: &str) -> Standalone {
    let mut shard = Standalone::start(name);
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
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
