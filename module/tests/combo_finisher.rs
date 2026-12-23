mod support;

use lyracore_shared::spell::taxonomy::{
    A_FLAG, A_IMMUNITY, CAST_FLAG_COMBO_FINISHER, E_ADD_COMBO, E_FINISHER_DAMAGE, P_MECHANIC,
    T_SELF, T_TARGET_ENEMY,
};

use lyracore_package_delta::fixture_ids::TEST_WOLF_ENTRY;
use lyracore_package_delta::packed_spell_effect_id;
use support::{number, poll_until, wait_for_event_rows, Standalone, POLL_TIMEOUT};

const CHARACTER: u64 = 1;
const FINISHER: u32 = 509_0110;
const STUN_IMMUNITY: u32 = 509_0111;
const BUILDER: u32 = 509_0112;
const PREMEDITATION: u32 = 509_0113;
// vmangos AuraType SPELL_AURA_RETAIN_COMBO_POINTS, kept in an A_FLAG effect's p1.
const AURA_RETAIN_COMBO_POINTS: i32 = 148;
// vmangos SharedDefines.h MECHANIC_STUN, and SpellMissInfo Immune.
const MECHANIC_STUN: u8 = 12;
const MISS_IMMUNE: u32 = 7;
// vmangos SpellDamageClass.
const DAMAGE_CLASS_MELEE: u8 = 2;

fn stage_finisher(name: &str) -> (Standalone, u64) {
    let mut standalone = Standalone::start(name);
    standalone.publish_module();
    standalone.assert_call("claim_operator", &[]);
    standalone.clear_schedule("game_creature_move_schedule");
    standalone.clear_schedule("game_melee_schedule");
    standalone.assert_call("debug_spawn_player_entity", &[&CHARACTER.to_string()]);
    standalone.assert_call(
        "debug_spawn_at_feet",
        &[&CHARACTER.to_string(), &TEST_WOLF_ENTRY.to_string(), "5.0"],
    );
    let wolf = standalone
        .query_rows(&format!(
            "SELECT guid FROM game_world_entity WHERE entry = {TEST_WOLF_ENTRY}"
        ))
        .iter()
        .map(|row| number::<u64>(row, "guid"))
        .max()
        .expect("the spawned wolf must exist");
    standalone.assert_sql(&format!(
        "UPDATE game_world_entity SET simulation_indexed = false, armor = 0, health = 100000, \
         max_health = 100000 WHERE guid = {wolf}"
    ));
    standalone.insert_row(
        "game_spell",
        &[
            ("spell_id", &FINISHER),
            ("name", &"Fixture Finisher"),
            ("range_yd", &5),
            ("school_mask", &1),
            ("damage_class", &DAMAGE_CLASS_MELEE),
            ("is_negative", &true),
            ("cast_flags", &CAST_FLAG_COMBO_FINISHER),
        ],
    );
    standalone.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(FINISHER, 0)),
            ("spell_id", &FINISHER),
            ("kind", &E_FINISHER_DAMAGE),
            ("base_points", &1),
            ("target", &T_TARGET_ENEMY),
            ("points_per_combo", &5.0),
        ],
    );
    standalone.insert_row(
        "game_combo_point",
        &[
            ("id", &0),
            ("owner_guid", &CHARACTER),
            ("target_guid", &wolf),
            ("points", &3),
        ],
    );

    (standalone, wolf)
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_finisher_adds_its_per_point_damage_and_spends_the_points() {
    let (standalone, wolf) = stage_finisher("combo-finisher");
    let held = format!("SELECT points FROM game_combo_point WHERE owner_guid = {CHARACTER}");
    for _ in 0..10 {
        let events = standalone.subscribe(&[&format!(
            "SELECT * FROM game_spell_cast_event_live WHERE spell_id = {FINISHER} AND kind = 2"
        )]);
        standalone.assert_call(
            "debug_cast_at",
            &[
                &CHARACTER.to_string(),
                &FINISHER.to_string(),
                &wolf.to_string(),
            ],
        );
        let go = wait_for_event_rows(&events, "game_spell_cast_event_live")
            .pop()
            .expect("the finisher must report its GO");
        if number::<u32>(&go, "miss_info") != 0 {
            let points = standalone.query_rows(&held);
            assert_eq!(
                points.len(),
                1,
                "an avoided finisher keeps its combo points"
            );
            assert_eq!(number::<u32>(&points[0], "points"), 3);
            continue;
        }
        // One base point plus five per point at three points is 16, or 32 on a melee crit.
        let damage = number::<u32>(&go, "damage");
        assert!(matches!(damage, 16 | 32), "damage {damage}");
        assert!(
            standalone.query_rows(&held).is_empty(),
            "the finisher must spend its combo points"
        );
        return;
    }
    panic!("ten finishers must land at least once");
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_finisher_that_a_mechanic_immunity_refuses_keeps_its_combo_points() {
    let (standalone, wolf) = stage_finisher("combo-finisher-immune");
    standalone.assert_sql(&format!(
        "UPDATE game_spell SET mechanic = {MECHANIC_STUN} WHERE spell_id = {FINISHER}"
    ));
    standalone.insert_row(
        "game_spell",
        &[
            ("spell_id", &STUN_IMMUNITY),
            ("name", &"Fixture Stun Immunity"),
            ("duration_ms", &600_000),
            ("spell_level", &1),
        ],
    );
    standalone.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(STUN_IMMUNITY, 0)),
            ("spell_id", &STUN_IMMUNITY),
            ("kind", &A_IMMUNITY),
            ("target", &T_SELF),
            ("p_0", &i32::from(MECHANIC_STUN)),
            ("p_0_kind", &P_MECHANIC),
        ],
    );
    standalone.assert_call(
        "debug_force_cast",
        &[&wolf.to_string(), &STUN_IMMUNITY.to_string()],
    );
    let events = standalone.subscribe(&[&format!(
        "SELECT * FROM game_spell_cast_event_live WHERE spell_id = {FINISHER} AND kind = 2"
    )]);
    standalone.assert_call(
        "debug_cast_at",
        &[
            &CHARACTER.to_string(),
            &FINISHER.to_string(),
            &wolf.to_string(),
        ],
    );
    let go = wait_for_event_rows(&events, "game_spell_cast_event_live")
        .pop()
        .expect("the finisher must report its GO");
    assert_eq!(number::<u32>(&go, "miss_info"), MISS_IMMUNE);
    let points = standalone.query_rows(&format!(
        "SELECT points FROM game_combo_point WHERE owner_guid = {CHARACTER}"
    ));
    assert_eq!(
        number::<u32>(&points[0], "points"),
        3,
        "vmangos Spell::finish keeps the points when an enemy target has a miss condition, Immune included"
    );
}

/// Cheap Shot's and Premeditation's shape: an add-combo effect of two points at the enemy, and for
/// Premeditation a 600 ms retain-combo-points Aura of two on the caster. Neither has a damage
/// class, so neither rolls a hit.
fn stage_builders(name: &str) -> (Standalone, u64) {
    let (standalone, wolf) = stage_finisher(name);
    for (spell_id, name, duration_ms) in [
        (BUILDER, "Fixture Two Point Builder", 0),
        (PREMEDITATION, "Fixture Premeditation", 600),
    ] {
        standalone.insert_row(
            "game_spell",
            &[
                ("spell_id", &spell_id),
                ("name", &name),
                ("range_yd", &5),
                ("is_negative", &true),
                ("duration_ms", &duration_ms),
                ("spell_level", &1),
            ],
        );
        standalone.insert_row(
            "game_spell_effect",
            &[
                ("id", &packed_spell_effect_id(spell_id, 0)),
                ("spell_id", &spell_id),
                ("kind", &E_ADD_COMBO),
                ("base_points", &2),
                ("target", &T_TARGET_ENEMY),
            ],
        );
    }
    standalone.insert_row(
        "game_spell_effect",
        &[
            ("id", &packed_spell_effect_id(PREMEDITATION, 1)),
            ("spell_id", &PREMEDITATION),
            ("effect_index", &1),
            ("kind", &A_FLAG),
            ("base_points", &2),
            ("target", &T_SELF),
            ("p_1", &AURA_RETAIN_COMBO_POINTS),
        ],
    );
    (standalone, wolf)
}

fn held_points(standalone: &Standalone) -> u32 {
    standalone
        .query_rows(&format!(
            "SELECT points FROM game_combo_point WHERE owner_guid = {CHARACTER}"
        ))
        .first()
        .map(|row| number::<u32>(row, "points"))
        .unwrap_or(0)
}

fn retain_auras(standalone: &Standalone) -> usize {
    standalone
        .query_rows(&format!(
            "SELECT id FROM game_aura WHERE target_guid = {CHARACTER} AND spell_id = {PREMEDITATION}"
        ))
        .len()
}

fn cast(standalone: &Standalone, spell_id: u32, wolf: u64) {
    standalone.assert_call(
        "debug_cast_at",
        &[
            &CHARACTER.to_string(),
            &spell_id.to_string(),
            &wolf.to_string(),
        ],
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn a_builder_adds_every_point_of_its_effect() {
    let (standalone, wolf) = stage_builders("combo-builder-points");
    cast(&standalone, BUILDER, wolf);
    assert_eq!(
        held_points(&standalone),
        5,
        "vmangos Spell::EffectAddComboPoints adds the effect's two points to the three held, capped at five"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn premeditation_points_lapse_when_its_aura_runs_out_on_an_unchanged_count() {
    let (standalone, wolf) = stage_builders("combo-retain-expiry");
    cast(&standalone, PREMEDITATION, wolf);
    assert_eq!(held_points(&standalone), 5);
    assert_eq!(
        retain_auras(&standalone),
        1,
        "the caster holds the retain Aura"
    );
    assert!(
        poll_until(POLL_TIMEOUT, || retain_auras(&standalone) == 0),
        "the retain Aura must expire"
    );
    assert_eq!(
        held_points(&standalone),
        3,
        "vmangos Aura::HandleAuraRetainComboPoints takes its two points back on expiry"
    );
}

#[test]
#[ignore = "requires the SpacetimeDB 2.14.0 CLI and Wasm toolchain"]
fn premeditation_points_stay_once_another_builder_changes_the_count() {
    let (standalone, wolf) = stage_builders("combo-retain-changed");
    standalone.assert_sql(&format!(
        "UPDATE game_combo_point SET points = 1 WHERE owner_guid = {CHARACTER}"
    ));
    cast(&standalone, PREMEDITATION, wolf);
    assert_eq!(held_points(&standalone), 3);
    cast(&standalone, BUILDER, wolf);
    assert_eq!(held_points(&standalone), 5);
    assert_eq!(
        retain_auras(&standalone),
        0,
        "vmangos Player::AddComboPoints removes the retain Aura without its debit"
    );
    std::thread::sleep(std::time::Duration::from_millis(1_200));
    assert_eq!(held_points(&standalone), 5);
}
