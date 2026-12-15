mod support;

use lyracore_package_delta::fixture_ids::TEST_WOLF_ENTRY;
use lyracore_package_delta::packed_spell_effect_id;
use lyracore_shared::spell::taxonomy::{
    A_CONTROL, A_INERT, A_MOD_DAMAGE_DONE_PCT, A_MOD_DAMAGE_TAKEN_FLAT, A_PROC_TRIGGER,
    CAST_FLAG_ALWAYS_HIT, CAST_FLAG_CANNOT_CRIT, CAST_FLAG_IGNORE_RESISTANCES,
    CAST_FLAG_JUDGEMENT_OF_COMMAND, E_DAMAGE, E_JUDGEMENT, E_TRIGGER, M_POLY, M_STUN, P_MECHANIC,
    P_SCHOOL_MASK, T_SELF, T_TARGET_ENEMY,
};
use support::Standalone;

const PLAYER: u64 = 1;
const WOLF_HEALTH: u32 = 10_000;
const MANA_BURN: u32 = 8129;
const DAMAGE_DONE_BUFF: u32 = 5090400;
// Seal of Righteousness (21084) and the Judgement of Righteousness (20187) its third effect names.
const SEAL: u32 = 5090401;
const RIGHTEOUSNESS: u32 = 5090411;
// Seal of Righteousness 20154, which names no Judgement and whose book successor is 21084.
const FIRST_SEAL: u32 = 5090412;
const JUDGEMENT: u32 = 5090402;
const HOLY_AND_SHADOW: i32 = 2 | 32;
const MELEE_ABILITY_PROC: u32 = 5090403;
const MELEE_ABILITY_STACK: u32 = 5090404;
const HARMFUL_SPELL_PROC: u32 = 5090405;
const HARMFUL_SPELL_STACK: u32 = 5090406;
// vmangos PROC_FLAG_DEAL_MELEE_ABILITY and PROC_FLAG_DEAL_HARMFUL_SPELL.
const DEAL_MELEE_ABILITY: u32 = 0x10;
const DEAL_HARMFUL_SPELL: u32 = 0x1_0000;
const SPELL_FAMILY_PALADIN: u8 = 10;
// vmangos CF_PALADIN_SEALS and CF_PALADIN_JUDGEMENT_OF_RIGHTEOUSNESS.
const CF_PALADIN_SEALS: u64 = 0x0800_0000;
const CF_PALADIN_JUDGEMENT_OF_RIGHTEOUSNESS: u64 = 0x0400;
const DAMAGE_CLASS_MAGIC: u8 = 1;
const RIGHTEOUSNESS_DAMAGE: i32 = 50;
// Seal of Command (20375), the Judgement of Command dummy (20425) its third effect names, the
// damage spell (20467) the dummy casts, and a stun.
const COMMAND_SEAL: u32 = 5090407;
const COMMAND_DUMMY: u32 = 5090408;
const COMMAND_DAMAGE: u32 = 5090409;
const STUN: u32 = 5090410;
const CF_PALADIN_SEAL_OF_COMMAND: u64 = 0x0200_0000;
const DAMAGE_CLASS_MELEE: u8 = 2;
const SPELL_ATTR_NO_ACTIVE_DEFENSE: u32 = 0x0020_0000;
const COMMAND_BASE_DAMAGE: i32 = 100;
const PHYSICAL_AND_HOLY_BUFF: u32 = 5090413;
const HOLY_DAMAGE_TAKEN: u32 = 5090414;
const PHYSICAL_AND_HOLY: i32 = 1 | 2;
const HOLY: i32 = 2;

fn stage() -> (Standalone, u64) {
    let mut shard = Standalone::start("spell-damage-done");
    shard.publish_module();
    shard.assert_call("claim_operator", &[]);
    shard.assert_call("install_guid_range", &["0"]);
    shard.assert_call("debug_spawn_player_entity", &["1"]);
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET godmode = true WHERE guid = {PLAYER}"
    ));
    shard.assert_call(
        "debug_spawn_at_feet",
        &["1", &TEST_WOLF_ENTRY.to_string(), "1.0"],
    );
    let wolf = shard
        .query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY}"
        ))
        .iter()
        .filter_map(|row| row["guid"].parse::<u64>().ok())
        .max()
        .expect("the spawned wolf must exist");
    let unit_bytes_0: u32 = shard.query_rows(&format!(
        "SELECT unit_bytes_0 FROM game_world_entity WHERE guid = {wolf}"
    ))[0]["unit_bytes_0"]
        .parse()
        .unwrap();
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET simulation_indexed = false, armor = 0, unit_bytes_0 = {}, \
         power = 1000, max_power = 1000 WHERE guid = {wolf}",
        unit_bytes_0 & 0x00FF_FFFF
    ));
    shard.clear_schedule("game_creature_move_schedule");
    shard.clear_schedule("game_melee_schedule");
    shard.assert_sql(&format!(
        "UPDATE game_spell SET cast_flags = {CAST_FLAG_ALWAYS_HIT}, gcd_ms = 0 WHERE spell_id = {MANA_BURN}"
    ));
    self_aura(
        &shard,
        DAMAGE_DONE_BUFF,
        "Damage done fixture",
        A_MOD_DAMAGE_DONE_PCT,
        20,
    );
    seal(&shard, SEAL, CF_PALADIN_SEALS, RIGHTEOUSNESS);
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &RIGHTEOUSNESS),
            ("name", &"Judgement of Righteousness fixture"),
            ("range_yd", &10),
            ("school_mask", &2),
            ("damage_class", &DAMAGE_CLASS_MAGIC),
            ("is_negative", &true),
            (
                "cast_flags",
                &(CAST_FLAG_ALWAYS_HIT | CAST_FLAG_CANNOT_CRIT | CAST_FLAG_IGNORE_RESISTANCES),
            ),
            ("gcd_ms", &0),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(RIGHTEOUSNESS, 0)),
            ("spell_id", &RIGHTEOUSNESS),
            ("kind", &E_DAMAGE),
            ("base_points", &RIGHTEOUSNESS_DAMAGE),
            ("target", &T_TARGET_ENEMY),
        ],
    );
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &JUDGEMENT),
            ("name", &"Judgement fixture"),
            ("range_yd", &10),
            ("school_mask", &2),
            ("is_negative", &true),
            ("cast_flags", &CAST_FLAG_ALWAYS_HIT),
            ("gcd_ms", &0),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(JUDGEMENT, 0)),
            ("spell_id", &JUDGEMENT),
            ("kind", &E_JUDGEMENT),
            ("target", &T_TARGET_ENEMY),
        ],
    );
    (shard, wolf)
}

fn self_aura(shard: &Standalone, spell_id: u32, name: &str, kind: u8, amount: i32) {
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &spell_id),
            ("name", &name),
            ("school_mask", &2),
            ("duration_ms", &600_000),
            ("gcd_ms", &0),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(spell_id, 0)),
            ("spell_id", &spell_id),
            ("kind", &kind),
            ("base_points", &amount),
            ("target", &T_SELF),
            ("p_0", &HOLY_AND_SHADOW),
            ("p_0_kind", &P_SCHOOL_MASK),
        ],
    );
}

fn damage_from(shard: &Standalone, wolf: u64, spell_id: u32) -> u32 {
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET health = {WOLF_HEALTH}, max_health = {WOLF_HEALTH}, \
         power = 1000 WHERE guid = {wolf}"
    ));
    shard.assert_call(
        "debug_cast_at",
        &["1", &spell_id.to_string(), &wolf.to_string()],
    );
    let health: u32 = shard.query_rows(&format!(
        "SELECT health FROM game_world_entity WHERE guid = {wolf}"
    ))[0]["health"]
        .parse()
        .unwrap();
    WOLF_HEALTH - health
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_judgement_of_righteousness_raises_the_melee_ability_flag_and_another_judgement_does_not() {
    let (shard, wolf) = stage();
    proc_aura(
        &shard,
        MELEE_ABILITY_PROC,
        DEAL_MELEE_ABILITY,
        MELEE_ABILITY_STACK,
    );
    proc_aura(
        &shard,
        HARMFUL_SPELL_PROC,
        DEAL_HARMFUL_SPELL,
        HARMFUL_SPELL_STACK,
    );

    shard.assert_call("debug_cast_at", &["1", &SEAL.to_string(), "1"]);
    assert!(damage_from(&shard, wolf, JUDGEMENT) > 0);
    assert_eq!(stacks(&shard, MELEE_ABILITY_STACK), 0);
    assert_eq!(stacks(&shard, HARMFUL_SPELL_STACK), 1);

    shard.assert_sql(&format!(
        "UPDATE game_spell SET family_name = {SPELL_FAMILY_PALADIN}, \
         family_flags = {CF_PALADIN_JUDGEMENT_OF_RIGHTEOUSNESS} WHERE spell_id = {RIGHTEOUSNESS}"
    ));
    shard.assert_call("debug_cast_at", &["1", &SEAL.to_string(), "1"]);
    assert!(damage_from(&shard, wolf, JUDGEMENT) > 0);
    assert_eq!(
        stacks(&shard, MELEE_ABILITY_STACK),
        1,
        "vmangos DoAllEffectOnTarget gives Judgement of Righteousness the melee ability flag"
    );
    assert_eq!(stacks(&shard, HARMFUL_SPELL_STACK), 1);
}

/// The Character holds a Proc on `proc_flags` that always adds a stack of `stack_spell` to it.
fn proc_aura(shard: &Standalone, spell_id: u32, proc_flags: u32, stack_spell: u32) {
    let proc_name = format!("Judgement proc fixture {spell_id}");
    let stack_name = format!("Judgement proc stack fixture {stack_spell}");
    shard.insert_rows(
        "game_spell",
        &[
            &[
                ("spell_id", &spell_id),
                ("name", &proc_name),
                ("duration_ms", &600_000),
                ("gcd_ms", &0),
                ("proc_flags", &proc_flags),
                ("proc_chance", &100u8),
            ],
            &[
                ("spell_id", &stack_spell),
                ("name", &stack_name),
                ("duration_ms", &600_000),
                ("gcd_ms", &0),
                ("max_stacks", &10u8),
            ],
        ],
    );
    for (id, kind, trigger_spell) in [
        (spell_id, A_PROC_TRIGGER, stack_spell),
        (stack_spell, A_INERT, 0),
    ] {
        shard.insert_row(
            "game_spell_effect",
            &[
                ("id", &packed_spell_effect_id(id, 0)),
                ("spell_id", &id),
                ("kind", &kind),
                ("target", &T_SELF),
                ("trigger_spell", &trigger_spell),
            ],
        );
    }
    shard.assert_call("debug_cast_at", &["1", &spell_id.to_string(), "1"]);
}

fn stacks(shard: &Standalone, spell_id: u32) -> u32 {
    shard
        .query_rows(&format!(
            "SELECT stacks FROM game_aura WHERE target_guid = {PLAYER} AND spell_id = {spell_id}"
        ))
        .first()
        .map_or(0, |row| row["stacks"].parse().unwrap())
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn percent_damage_done_raises_mana_burn_and_judgement() {
    let (shard, wolf) = stage();
    // Mana Burn drains 100 mana and deals half of it.
    assert_eq!(damage_from(&shard, wolf, MANA_BURN), 50);
    shard.assert_call("debug_cast_at", &["1", &SEAL.to_string(), "1"]);
    assert_eq!(damage_from(&shard, wolf, JUDGEMENT), 50);

    shard.assert_call("debug_cast_at", &["1", &DAMAGE_DONE_BUFF.to_string(), "1"]);
    assert_eq!(damage_from(&shard, wolf, MANA_BURN), 60);
    shard.assert_call("debug_cast_at", &["1", &SEAL.to_string(), "1"]);
    assert_eq!(damage_from(&shard, wolf, JUDGEMENT), 60);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_judgement_under_seal_of_command_lands_its_judgement_of_command_and_ends_the_seal() {
    let (shard, wolf) = stage();
    command_fixture(&shard);
    proc_aura(
        &shard,
        MELEE_ABILITY_PROC,
        DEAL_MELEE_ABILITY,
        MELEE_ABILITY_STACK,
    );
    shard.assert_call("debug_cast_at", &["1", &COMMAND_SEAL.to_string(), "1"]);

    assert_eq!(
        damage_from(&shard, wolf, JUDGEMENT),
        50,
        "vmangos halves Judgement of Command's base damage against a target that is not stunned"
    );
    assert_eq!(aura_count(&shard, PLAYER, COMMAND_SEAL), 0);
    assert_eq!(
        stacks(&shard, MELEE_ABILITY_STACK),
        1,
        "Judgement of Command is a melee Spell, so its hit raises the melee ability flag"
    );
    assert_eq!(
        damage_from(&shard, wolf, JUDGEMENT),
        0,
        "the Seal has ended"
    );
}

fn land_stun(shard: &Standalone, wolf: u64) {
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    cast_stun(shard, wolf);
}

fn cast_stun(shard: &Standalone, wolf: u64) {
    shard.assert_call(
        "debug_cast_at",
        &["1", &STUN.to_string(), &wolf.to_string()],
    );
    // Player crowd control lands at the next 400 ms boundary.
    shard.assert_call("debug_advance_roll_batch", &["8"]);
    assert_eq!(aura_count(shard, wolf, STUN), 1);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_judgement_of_command_deals_its_full_base_damage_to_a_stunned_target() {
    let (shard, wolf) = stage();
    command_fixture(&shard);
    land_stun(&shard, wolf);
    shard.assert_call("debug_cast_at", &["1", &COMMAND_SEAL.to_string(), "1"]);

    assert_eq!(
        damage_from(&shard, wolf, JUDGEMENT),
        COMMAND_BASE_DAMAGE as u32
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_judgement_of_command_counts_gouge_as_a_stun() {
    let (shard, wolf) = stage();
    command_fixture(&shard);
    // Gouge stuns through SPELL_AURA_MOD_STUN (12) but imports with the Polymorph mechanic.
    shard.assert_sql(&format!(
        "UPDATE game_spell_effect SET p_0 = {M_POLY}, p_1 = 12 WHERE id = {}",
        packed_spell_effect_id(STUN, 0)
    ));
    land_stun(&shard, wolf);
    shard.assert_call("debug_cast_at", &["1", &COMMAND_SEAL.to_string(), "1"]);

    assert_eq!(
        damage_from(&shard, wolf, JUDGEMENT),
        COMMAND_BASE_DAMAGE as u32,
        "vmangos UNIT_STATE_STUNNED"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn holy_percent_damage_done_raises_a_judgement_of_command_as_a_magic_spell() {
    let (shard, wolf) = stage();
    command_fixture(&shard);
    shard.assert_call("debug_cast_at", &["1", &DAMAGE_DONE_BUFF.to_string(), "1"]);
    shard.assert_call("debug_cast_at", &["1", &COMMAND_SEAL.to_string(), "1"]);

    assert_eq!(
        damage_from(&shard, wolf, JUDGEMENT),
        60,
        "vmangos PaladinJudgementOfCommandDamageScript applies SpellDamageBonusDone"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_judgement_of_command_takes_melee_damage_done_after_its_spell_damage_done() {
    let (shard, wolf) = stage();
    command_fixture(&shard);
    self_aura(
        &shard,
        PHYSICAL_AND_HOLY_BUFF,
        "Physical and holy damage done fixture",
        A_MOD_DAMAGE_DONE_PCT,
        20,
    );
    shard.assert_sql(&format!(
        "UPDATE game_spell_effect SET p_0 = {PHYSICAL_AND_HOLY} \
         WHERE spell_id = {PHYSICAL_AND_HOLY_BUFF}"
    ));
    shard.assert_call(
        "debug_cast_at",
        &["1", &PHYSICAL_AND_HOLY_BUFF.to_string(), "1"],
    );
    shard.assert_call("debug_cast_at", &["1", &COMMAND_SEAL.to_string(), "1"]);

    assert_eq!(
        damage_from(&shard, wolf, JUDGEMENT),
        72,
        "half of 100, then 20 percent as a magic Spell and 20 percent as a melee Spell"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_judgement_of_command_counts_holy_damage_taken_as_a_magic_and_as_a_melee_spell() {
    let (shard, wolf) = stage();
    command_fixture(&shard);
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &HOLY_DAMAGE_TAKEN),
            ("name", &"Holy damage taken fixture"),
            ("range_yd", &10),
            ("duration_ms", &600_000),
            ("is_negative", &true),
            ("cast_flags", &CAST_FLAG_ALWAYS_HIT),
            ("gcd_ms", &0),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(HOLY_DAMAGE_TAKEN, 0)),
            ("spell_id", &HOLY_DAMAGE_TAKEN),
            ("kind", &A_MOD_DAMAGE_TAKEN_FLAT),
            ("base_points", &10),
            ("target", &T_TARGET_ENEMY),
            ("p_0", &HOLY),
            ("p_0_kind", &P_SCHOOL_MASK),
        ],
    );
    shard.assert_sql(&format!(
        "UPDATE game_spell_effect SET bonus_coefficient = 1.0 WHERE spell_id = {COMMAND_DAMAGE}"
    ));
    shard.assert_call(
        "debug_cast_at",
        &["1", &HOLY_DAMAGE_TAKEN.to_string(), &wolf.to_string()],
    );
    shard.assert_call("debug_cast_at", &["1", &COMMAND_SEAL.to_string(), "1"]);

    assert_eq!(
        damage_from(&shard, wolf, JUDGEMENT),
        70,
        "vmangos SpellDamageBonusTaken and MeleeDamageBonusTaken each add the 10"
    );
}

/// Seal of Command names the dummy in its third effect, and the dummy casts the damage spell.
fn command_fixture(shard: &Standalone) {
    seal(
        shard,
        COMMAND_SEAL,
        CF_PALADIN_SEAL_OF_COMMAND,
        COMMAND_DUMMY,
    );
    shard.insert_rows(
        "game_spell",
        &[
            &[
                ("spell_id", &COMMAND_DUMMY),
                ("name", &"Judgement of Command dummy fixture"),
                ("range_yd", &10),
                ("school_mask", &2),
                ("is_negative", &true),
                ("cast_flags", &CAST_FLAG_ALWAYS_HIT),
                ("gcd_ms", &0),
            ],
            &[
                ("spell_id", &COMMAND_DAMAGE),
                ("name", &"Judgement of Command damage fixture"),
                ("range_yd", &10),
                ("school_mask", &2),
                ("damage_class", &DAMAGE_CLASS_MELEE),
                ("attributes", &SPELL_ATTR_NO_ACTIVE_DEFENSE),
                ("is_negative", &true),
                (
                    "cast_flags",
                    &(CAST_FLAG_ALWAYS_HIT
                        | CAST_FLAG_CANNOT_CRIT
                        | CAST_FLAG_IGNORE_RESISTANCES
                        | CAST_FLAG_JUDGEMENT_OF_COMMAND),
                ),
                ("gcd_ms", &0),
            ],
            &[
                ("spell_id", &STUN),
                ("name", &"Judgement stun fixture"),
                ("range_yd", &10),
                ("duration_ms", &600_000),
                ("is_negative", &true),
                ("cast_flags", &CAST_FLAG_ALWAYS_HIT),
                ("gcd_ms", &0),
            ],
        ],
    );
    shard.insert_rows(
        "game_spell_effect",
        &[
            &[
                ("id", &packed_spell_effect_id(COMMAND_DUMMY, 0)),
                ("spell_id", &COMMAND_DUMMY),
                ("kind", &E_TRIGGER),
                ("target", &T_TARGET_ENEMY),
                ("trigger_spell", &COMMAND_DAMAGE),
            ],
            &[
                ("id", &packed_spell_effect_id(COMMAND_DAMAGE, 0)),
                ("spell_id", &COMMAND_DAMAGE),
                ("kind", &E_DAMAGE),
                ("base_points", &COMMAND_BASE_DAMAGE),
                ("target", &T_TARGET_ENEMY),
            ],
            &[
                ("id", &packed_spell_effect_id(STUN, 0)),
                ("spell_id", &STUN),
                ("kind", &A_CONTROL),
                ("target", &T_TARGET_ENEMY),
                ("p_0", &M_STUN),
                ("p_0_kind", &P_MECHANIC),
            ],
        ],
    );
}

fn aura_count(shard: &Standalone, unit: u64, spell_id: u32) -> usize {
    shard
        .query_rows(&format!(
            "SELECT id FROM game_aura WHERE target_guid = {unit} AND spell_id = {spell_id}"
        ))
        .len()
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_new_seal_ends_the_seal_the_caster_holds() {
    let (shard, _) = stage();
    command_fixture(&shard);
    shard.assert_call("debug_cast_at", &["1", &SEAL.to_string(), "1"]);
    shard.assert_call("debug_cast_at", &["1", &COMMAND_SEAL.to_string(), "1"]);

    assert_eq!(aura_count(&shard, PLAYER, SEAL), 0, "vmangos SPELL_SEAL");
    assert_eq!(aura_count(&shard, PLAYER, COMMAND_SEAL), 1);
}

/// A Paladin Seal whose third effect names `judgement`, as vmangos Seals do.
fn seal(shard: &Standalone, spell_id: u32, family_flags: u64, judgement: u32) {
    let name = format!("Seal fixture {spell_id}");
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &spell_id),
            ("name", &name),
            ("duration_ms", &600_000),
            ("gcd_ms", &0),
            ("family_name", &SPELL_FAMILY_PALADIN),
            ("family_flags", &family_flags),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(spell_id, 2)),
            ("spell_id", &spell_id),
            ("effect_index", &2u8),
            ("kind", &A_INERT),
            ("base_points", &(judgement as i32)),
            ("target", &T_SELF),
        ],
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn learning_the_seal_that_succeeds_another_moves_the_bar_button_to_it() {
    let (shard, wolf) = stage();
    // 20154 has no third effect; base points 0 name no Judgement.
    seal(&shard, FIRST_SEAL, CF_PALADIN_SEALS, 0);
    shard.insert_row(
        "game_spell_book_successor",
        &[("spell_id", &FIRST_SEAL), ("successor_spell_id", &SEAL)],
    );
    shard.assert_call("debug_learn_spell", &["1", &FIRST_SEAL.to_string()]);
    shard.assert_sql(&format!(
        "DELETE FROM game_player_action WHERE character_guid = {PLAYER} AND button = 1"
    ));
    shard.insert_row(
        "game_player_action",
        &[
            ("id", &5090412u64),
            ("character_guid", &PLAYER),
            ("button", &1u8),
            ("action", &FIRST_SEAL),
        ],
    );
    shard.assert_call("debug_cast_at", &["1", &FIRST_SEAL.to_string(), "1"]);
    assert_eq!(
        damage_from(&shard, wolf, JUDGEMENT),
        0,
        "the first Seal names no Judgement"
    );
    assert_eq!(aura_count(&shard, PLAYER, FIRST_SEAL), 1);

    shard.assert_call("debug_learn_spell", &["1", &SEAL.to_string()]);
    let known = |spell_id: u32| {
        shard
            .query_rows(&format!(
                "SELECT id FROM game_player_spell WHERE character_guid = {PLAYER} \
                 AND spell_id = {spell_id}"
            ))
            .len()
    };
    assert_eq!(
        known(FIRST_SEAL),
        1,
        "vmangos keeps it as an inactive spell"
    );
    assert_eq!(known(SEAL), 1);
    assert_eq!(
        shard.query_rows(&format!(
            "SELECT action FROM game_player_action WHERE character_guid = {PLAYER} AND button = 1"
        ))[0]["action"],
        SEAL.to_string()
    );

    shard.assert_call("debug_cast_at", &["1", &SEAL.to_string(), "1"]);
    assert_eq!(aura_count(&shard, PLAYER, FIRST_SEAL), 0);
    assert_eq!(
        damage_from(&shard, wolf, JUDGEMENT),
        RIGHTEOUSNESS_DAMAGE as u32,
        "Judgement under the Seal that remains casts Judgement of Righteousness"
    );
}

fn flag(shard: &Standalone, source: i32, misc: i32, points: i32) -> u32 {
    let id = 5_094_000 + source as u32;
    self_aura(
        shard,
        id,
        &format!("Source aura {source}"),
        lyracore_shared::spell::taxonomy::A_FLAG,
        points,
    );
    shard.assert_sql(&format!(
        "UPDATE game_spell_effect SET p_0 = {misc}, p_1 = {source} WHERE spell_id = {id}"
    ));
    id
}

fn apply_flag(shard: &Standalone, unit: u64, spell: u32) {
    shard.assert_call("debug_force_cast", &[&unit.to_string(), &spell.to_string()]);
}

fn unit_health(shard: &Standalone, unit: u64) -> u32 {
    support::number(
        &shard.query_rows(&format!(
            "SELECT health FROM game_world_entity WHERE guid = {unit}"
        ))[0],
        "health",
    )
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn spirit_and_outgoing_healing_change_landed_damage_and_healing() {
    use lyracore_shared::spell::taxonomy::E_HEAL;
    const HEAL: u32 = 5_094_300;
    let (shard, wolf) = stage();
    self_aura(&shard, HEAL, "Direct heal", E_HEAL, 100);
    shard.assert_sql(&format!(
        "UPDATE game_spell SET cast_flags = {CAST_FLAG_CANNOT_CRIT} WHERE spell_id = {HEAL}"
    ));
    for id in [RIGHTEOUSNESS, HEAL] {
        shard.assert_sql(&format!(
            "UPDATE game_spell_effect SET bonus_coefficient = 1 WHERE spell_id = {id}"
        ));
    }
    let heal = || {
        shard.assert_sql("UPDATE game_world_entity SET health = 100, max_health = 1000, spirit = 100 WHERE guid = 1");
        apply_flag(&shard, PLAYER, HEAL);
        unit_health(&shard, PLAYER) - 100
    };
    assert_eq!(heal(), 100);
    let base = damage_from(&shard, wolf, RIGHTEOUSNESS);
    apply_flag(&shard, PLAYER, flag(&shard, 174, HOLY, 20));
    assert_eq!(damage_from(&shard, wolf, RIGHTEOUSNESS), base + 20);
    assert_eq!(heal(), 100);
    apply_flag(&shard, PLAYER, flag(&shard, 175, 0, 20));
    assert_eq!(heal(), 120);
    apply_flag(&shard, PLAYER, flag(&shard, 136, 0, 25));
    assert_eq!(heal(), 150);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn frost_crit_requires_the_chill_stacks_or_a_frozen_shatter_target() {
    let (shard, wolf) = stage();
    command_fixture(&shard);
    let flags = CAST_FLAG_ALWAYS_HIT | CAST_FLAG_IGNORE_RESISTANCES;
    shard.assert_sql(&format!("UPDATE game_spell SET school_mask = 16, family_name = 3, cast_flags = {flags} WHERE spell_id = {RIGHTEOUSNESS}"));
    shard.assert_sql(&format!(
        "UPDATE game_spell SET school_mask = 16 WHERE spell_id = {STUN}"
    ));
    shard.assert_sql(&format!(
        "UPDATE game_spell_effect SET p_1 = 12 WHERE spell_id = {STUN}"
    ));
    shard.insert_row(
        "game_conformance_held_spell_draw",
        &[
            ("caster_guid", &PLAYER),
            ("target_guid", &wolf),
            ("draw", &(1u32 << 30)),
        ],
    );
    let hit = || damage_from(&shard, wolf, RIGHTEOUSNESS);
    let normal = hit();
    assert_eq!(normal, 50);
    // Two 15-point stacks cross the held 25% roll. One stack does not.
    let chill = flag(&shard, 179, 16, 15);
    shard.assert_sql(&format!(
        "UPDATE game_spell SET max_stacks = 5 WHERE spell_id = {chill}"
    ));
    apply_flag(&shard, wolf, chill);
    assert_eq!(hit(), normal);
    apply_flag(&shard, wolf, chill);
    assert_eq!(hit(), 75);
    shard.assert_call(
        "debug_shed_spell_auras",
        &[&wolf.to_string(), &chill.to_string()],
    );
    // Start the clock before applying Shatter so its ten-minute duration spans the stun.
    shard.assert_call("debug_start_virtual_clock", &["1800000000000000"]);
    let shatter = flag(&shard, 112, 913, 0);
    apply_flag(&shard, PLAYER, shatter);
    assert_eq!(hit(), normal);
    cast_stun(&shard, wolf);
    assert_eq!(aura_count(&shard, PLAYER, shatter), 1);
    assert_eq!(hit(), 75);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn dispel_magic_strips_enemy_buffs_and_keeps_that_polarity_on_reflection() {
    use lyracore_shared::spell::taxonomy::{E_DISPEL, T_TARGET_ANY};
    let (shard, wolf) = stage();
    const DISPEL: u32 = 5090455;
    shard.assert_sql("UPDATE game_world_entity SET godmode = false WHERE guid = 1");
    shard.assert_sql(&format!(
        "UPDATE game_spell SET dispel_type = 1 WHERE spell_id = {DAMAGE_DONE_BUFF}"
    ));
    shard.insert_row(
        "game_spell",
        &[
            ("spell_id", &DISPEL),
            ("name", &"Dispel Magic"),
            ("school_mask", &2),
            ("damage_class", &1),
            ("cast_flags", &CAST_FLAG_ALWAYS_HIT),
            ("range_yd", &30),
            ("gcd_ms", &0),
        ],
    );
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(DISPEL, 0)),
            ("spell_id", &DISPEL),
            ("kind", &E_DISPEL),
            ("target", &T_TARGET_ANY),
            ("base_points", &1),
            ("p_0", &1),
        ],
    );
    let dispel = || {
        shard.assert_call(
            "debug_cast_at",
            &["1", &DISPEL.to_string(), &wolf.to_string()],
        )
    };
    apply_flag(&shard, PLAYER, DAMAGE_DONE_BUFF);
    apply_flag(&shard, wolf, DAMAGE_DONE_BUFF);
    dispel();
    assert_eq!(aura_count(&shard, wolf, DAMAGE_DONE_BUFF), 0);
    assert_eq!(aura_count(&shard, PLAYER, DAMAGE_DONE_BUFF), 1);

    apply_flag(&shard, wolf, DAMAGE_DONE_BUFF);
    apply_flag(&shard, wolf, flag(&shard, 28, 0, 100));
    dispel();
    assert_eq!(aura_count(&shard, wolf, DAMAGE_DONE_BUFF), 1);
    assert_eq!(aura_count(&shard, PLAYER, DAMAGE_DONE_BUFF), 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn universal_reflection_returns_the_hit_and_barkskin_removes_its_linked_aura() {
    let (shard, wolf) = stage();
    shard.assert_sql("UPDATE game_world_entity SET godmode = false, health = 1000, max_health = 1000 WHERE guid = 1");
    apply_flag(&shard, wolf, flag(&shard, 28, 0, 100));
    assert_eq!(damage_from(&shard, wolf, RIGHTEOUSNESS), 0);
    assert_eq!(unit_health(&shard, PLAYER), 950);
    let parent = flag(&shard, 192, DAMAGE_DONE_BUFF as i32, 0);
    apply_flag(&shard, PLAYER, parent);
    assert_eq!(aura_count(&shard, PLAYER, DAMAGE_DONE_BUFF), 1);
    shard.assert_call("debug_shed_spell_auras", &["1", &parent.to_string()]);
    assert_eq!(aura_count(&shard, PLAYER, DAMAGE_DONE_BUFF), 0);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn offhand_specialization_and_shield_block_value_scale_their_own_hand() {
    use lyracore_package_delta::fixture_ids::FIXTURE_BLADE;
    let (shard, wolf) = stage();
    shard.assert_sql(&format!("UPDATE game_item_template SET damage_min = 40, damage_max = 40, inventory_type = 13 WHERE entry = {FIXTURE_BLADE}"));
    shard.assert_call("debug_equip_offhand", &["1", &FIXTURE_BLADE.to_string()]);
    let swing = |attacker: u64, defender: u64, key: &str, column: &str| -> u32 {
        shard.assert_call(
            "debug_compute_swing",
            &[&attacker.to_string(), &defender.to_string()],
        );
        support::number(
            &shard.query_rows(&format!(
                "SELECT * FROM game_debug_readout WHERE key = '{key}'"
            ))[0],
            column,
        )
    };
    let off = || swing(PLAYER, wolf, "offhand_swing", "base_min");
    let main = || swing(PLAYER, wolf, "swing", "base_min");
    let (before, primary) = (off(), main());
    assert!(before > 0);
    apply_flag(&shard, PLAYER, flag(&shard, 122, 0, 100));
    assert!((before * 2..=before * 2 + 1).contains(&off()));
    assert_eq!(main(), primary);
    shard.assert_sql(&format!("UPDATE game_item_template SET class = 4, subclass = 6, inventory_type = 14, block_value = 20 WHERE entry = {FIXTURE_BLADE}"));
    shard.assert_sql("UPDATE game_world_entity SET unit_bytes_2 = 1, strength = 20 WHERE guid = 1");
    let block = || swing(wolf, PLAYER, "swing", "block_value");
    let value = block();
    assert_eq!(value, 20, "shield + strength / 20 - 1");
    apply_flag(&shard, PLAYER, flag(&shard, 150, 0, 50));
    assert_eq!(block(), value * 3 / 2);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn slaying_scales_matching_crits_and_critical_threat_uses_the_school_mask() {
    let (shard, wolf) = stage();
    let flags = CAST_FLAG_ALWAYS_HIT | CAST_FLAG_IGNORE_RESISTANCES;
    shard.assert_sql(&format!(
        "UPDATE game_spell SET cast_flags = {flags} WHERE spell_id = {RIGHTEOUSNESS}"
    ));
    shard.insert_row(
        "game_conformance_held_spell_draw",
        &[
            ("caster_guid", &PLAYER),
            ("target_guid", &wolf),
            ("draw", &0u32),
        ],
    );
    apply_flag(&shard, wolf, flag(&shard, 179, HOLY, 100));
    apply_flag(&shard, PLAYER, flag(&shard, 169, 1, 20));
    apply_flag(&shard, PLAYER, flag(&shard, 183, HOLY, -25));
    let threat = || -> i64 {
        shard
            .query_rows(&format!(
                "SELECT threat FROM game_threat WHERE creature_guid = {wolf} AND source_guid = 1"
            ))
            .first()
            .map_or(0, |r| support::number(r, "threat"))
    };
    let before = threat();
    assert_eq!(damage_from(&shard, wolf, RIGHTEOUSNESS), 90);
    assert_eq!(threat() - before, 67);
    shard.assert_sql(&format!(
        "UPDATE game_creature_template SET creature_type = 7 WHERE entry = {TEST_WOLF_ENTRY}"
    ));
    assert_eq!(damage_from(&shard, wolf, RIGHTEOUSNESS), 75);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn mechanical_patch_heals_a_living_machine() {
    use lyracore_shared::spell::taxonomy::{E_SCRIPTED, MECHANICAL_TYPE, T_TARGET_ALLY};
    let (shard, wolf) = stage();
    let faction = shard.query_rows("SELECT faction_template FROM game_world_entity WHERE guid = 1")
        [0]["faction_template"]
        .clone();
    shard.assert_sql(&format!("UPDATE game_creature_template SET creature_type = {MECHANICAL_TYPE} WHERE entry = {TEST_WOLF_ENTRY}"));
    shard.assert_sql(&format!("UPDATE game_world_entity SET faction_template = {faction}, health = 100, max_health = 1000 WHERE guid = {wolf}"));
    self_aura(&shard, 15057, "Mechanical Patch Kit", E_SCRIPTED, 700);
    shard.assert_sql("UPDATE game_spell SET range_yd = 10 WHERE spell_id = 15057");
    shard.assert_sql(&format!(
        "UPDATE game_spell_effect SET p_1 = 75, target = {T_TARGET_ALLY} WHERE spell_id = 15057"
    ));
    shard.assert_call("debug_cast_at", &["1", "15057", &wolf.to_string()]);
    assert_eq!(unit_health(&shard, wolf), 800);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn death_item_auras_grant_one_shard_and_a_separate_capture_item() {
    use lyracore_package_delta::fixture_ids::FIXTURE_JERKY;
    use lyracore_shared::spell::taxonomy::A_FLAG;
    let (shard, wolf) = stage();
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET level = 60 WHERE guid = {wolf}"
    ));
    for (id, item) in [(5094111, 6265), (5094112, 6265), (5094113, FIXTURE_JERKY)] {
        self_aura(&shard, id, &format!("Death reward {id}"), A_FLAG, 1);
        shard.assert_sql(&format!("UPDATE game_spell SET range_yd = 10, is_negative = true, cast_flags = {CAST_FLAG_ALWAYS_HIT} WHERE spell_id = {id}"));
        shard.assert_sql(&format!("UPDATE game_spell_effect SET p_0 = {item}, p_1 = 86, target = {T_TARGET_ENEMY} WHERE spell_id = {id}"));
        shard.assert_call("debug_cast_at", &["1", &id.to_string(), &wolf.to_string()]);
        assert_eq!(aura_count(&shard, wolf, id), 1);
    }
    let held = |entry: u32| -> u32 {
        shard.query_rows(&format!("SELECT stack_count FROM game_item_instance WHERE owner_guid = 1 AND entry = {entry}")).iter().map(|r|support::number::<u32>(r,"stack_count")).sum()
    };
    let before = (held(6265), held(FIXTURE_JERKY));
    shard.assert_call("debug_apply_damage", &[&wolf.to_string(), "10", "1"]);
    shard.assert_call("debug_kill_creature", &["1", &wolf.to_string()]);
    assert_eq!(
        (held(6265), held(FIXTURE_JERKY)),
        (before.0 + 1, before.1 + 1)
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn lay_on_hands_uses_caster_health_and_only_percentage_healing_bonuses() {
    use lyracore_shared::spell::taxonomy::{E_HEAL_MAX_HEALTH, T_TARGET_ANY};
    let (shard, wolf) = stage();
    const HANDS: u32 = 5_094_301;
    self_aura(&shard, HANDS, "Lay on Hands", E_HEAL_MAX_HEALTH, 0);
    shard.assert_sql(&format!("UPDATE game_spell SET damage_class = 1, range_yd = 40, cast_flags = {CAST_FLAG_CANNOT_CRIT} WHERE spell_id = {HANDS}"));
    shard.assert_sql(&format!("UPDATE game_spell_effect SET target = {T_TARGET_ANY}, bonus_coefficient = 1 WHERE spell_id = {HANDS}"));
    apply_flag(&shard, PLAYER, flag(&shard, 175, 0, 100));
    apply_flag(&shard, PLAYER, flag(&shard, 136, 0, 25));
    apply_flag(&shard, wolf, flag(&shard, 118, 0, -50));
    shard.assert_sql("UPDATE game_world_entity SET health = 100, max_health = 400 WHERE guid = 1");
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET health = 100, max_health = 1000 WHERE guid = {wolf}"
    ));
    shard.assert_call(
        "debug_force_cast_at",
        &["1", &HANDS.to_string(), &wolf.to_string()],
    );
    assert_eq!(unit_health(&shard, wolf), 350);
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn totem_periodic_spells_snapshot_owner_bonuses_but_keep_the_totem_as_caster() {
    use lyracore_shared::spell::taxonomy::{A_PERIODIC_DAMAGE, A_PERIODIC_HEAL, TOTEM_TYPE};
    let (shard, totem) = stage();
    shard.assert_sql(&format!("UPDATE game_creature_template SET creature_type = {TOTEM_TYPE} WHERE entry = {TEST_WOLF_ENTRY}"));
    shard.assert_sql(&format!(
        "UPDATE game_world_entity SET owner_guid = 1 WHERE guid = {totem}"
    ));
    apply_flag(&shard, PLAYER, DAMAGE_DONE_BUFF);
    apply_flag(&shard, PLAYER, flag(&shard, 136, 0, 25));
    for (id, kind, expected) in [
        (5_094_302, A_PERIODIC_HEAL, 125),
        (5_094_303, A_PERIODIC_DAMAGE, 120),
    ] {
        self_aura(&shard, id, "Totem pulse", kind, 100);
        shard.assert_sql(&format!(
            "UPDATE game_spell SET damage_class = 1 WHERE spell_id = {id}"
        ));
        shard.assert_sql(&format!(
            "UPDATE game_spell_effect SET period_ms = 10000 WHERE spell_id = {id}"
        ));
        apply_flag(&shard, totem, id);
        let rows=shard.query_rows(&format!("SELECT caster_guid, amount FROM game_aura WHERE spell_id = {id} AND target_guid = {totem}"));
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["caster_guid"], totem.to_string());
        assert_eq!(rows[0]["amount"], expected.to_string());
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn force_of_will_scales_only_the_matching_holy_nova_heal() {
    use lyracore_shared::spell::taxonomy::{A_SPELLMOD_PCT, E_HEAL, P_SPELLMOD_OP};
    let (shard, _) = stage();
    let talent = 5_094_304;
    self_aura(&shard, talent, "Force of Will", A_SPELLMOD_PCT, 5);
    shard.assert_sql(&format!(
        "UPDATE game_spell SET family_name = 6 WHERE spell_id = {talent}"
    ));
    shard.assert_sql(&format!("UPDATE game_spell_effect SET p_0 = 0, p_0_kind = {P_SPELLMOD_OP}, p_1 = 5775504 WHERE spell_id = {talent}"));
    apply_flag(&shard, PLAYER, talent);
    for (id, mask, expected) in [(5_094_305, 138412032, 205), (5_094_306, 134217728, 200)] {
        self_aura(&shard, id, "Holy Nova", E_HEAL, 100);
        shard.assert_sql(&format!("UPDATE game_spell SET damage_class = 1, family_name = 6, family_flags = {mask}, cast_flags = {CAST_FLAG_CANNOT_CRIT} WHERE spell_id = {id}"));
        shard.assert_sql(
            "UPDATE game_world_entity SET health = 100, max_health = 1000 WHERE guid = 1",
        );
        apply_flag(&shard, PLAYER, id);
        assert_eq!(unit_health(&shard, PLAYER), expected);
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn priest_shields_take_healing_and_mage_wards_take_damage_power() {
    use lyracore_shared::spell::taxonomy::{A_ABSORB, A_MOD_DAMAGE_DONE_FLAT, A_MOD_HEALING};
    let (shard, _) = stage();
    self_aura(&shard, 5094310, "Healing", A_MOD_HEALING, 200);
    self_aura(&shard, 5094311, "Spell damage", A_MOD_DAMAGE_DONE_FLAT, 100);
    shard.assert_sql("UPDATE game_spell SET equipped_item_class = -1 WHERE spell_id = 5094311");
    apply_flag(&shard, PLAYER, 5094310);
    apply_flag(&shard, PLAYER, 5094311);
    for (id, family, mask, expected) in [(5094312, 6, 1, 120), (5094313, 3, 8, 110)] {
        self_aura(&shard, id, "School absorb", A_ABSORB, 100);
        shard.assert_sql(&format!(
            "UPDATE game_spell SET family_name = {family}, family_flags = {mask} WHERE spell_id = {id}"
        ));
        shard.assert_sql(&format!(
            "UPDATE game_spell_effect SET bonus_coefficient = 0.1 WHERE spell_id = {id}"
        ));
        apply_flag(&shard, PLAYER, id);
        let rows = shard.query_rows(&format!(
            "SELECT amount_remaining FROM game_aura WHERE target_guid = {PLAYER} AND spell_id = {id}"
        ));
        assert_eq!(
            support::number::<i32>(&rows[0], "amount_remaining"),
            expected
        );
    }
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn blessing_of_light_selects_the_recipient_bonus_before_the_heal_coefficient() {
    use lyracore_shared::spell::taxonomy::{A_FLAG, E_HEAL};
    let (shard, _) = stage();
    let blessing = flag(&shard, 4, 0, 400);
    shard.assert_sql(&format!("UPDATE game_spell SET family_name = 10, family_flags = 268435456, visual_id = 300 WHERE spell_id = {blessing}"));
    shard.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(blessing, 1)),
            ("spell_id", &blessing),
            ("effect_index", &1),
            ("kind", &A_FLAG),
            ("base_points", &114),
            ("target", &T_SELF),
            ("p_1", &4),
        ],
    );
    apply_flag(&shard, PLAYER, blessing);
    for (id, mask, expected) in [
        (5_094_310, 0x8000_0000u64, 400),
        (5_094_311, 0x4000_2000, 257),
        (5_094_312, 0x4000, 200),
    ] {
        self_aura(&shard, id, "Paladin heal", E_HEAL, 100);
        shard.assert_sql(&format!("UPDATE game_spell SET damage_class = 1, family_name = 10, family_flags = {mask}, cast_flags = {CAST_FLAG_CANNOT_CRIT} WHERE spell_id = {id}"));
        shard.assert_sql(&format!(
            "UPDATE game_spell_effect SET bonus_coefficient = 0.5 WHERE spell_id = {id}"
        ));
        shard.assert_sql(
            "UPDATE game_world_entity SET health = 100, max_health = 1000 WHERE guid = 1",
        );
        apply_flag(&shard, PLAYER, id);
        assert_eq!(unit_health(&shard, PLAYER), expected);
    }
}
