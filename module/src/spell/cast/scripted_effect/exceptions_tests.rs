use super::*;

fn script(id: u32, index: u8) -> Outcome {
    outcome(
        id,
        E_SCRIPTED,
        index,
        false,
        || unreachable!(),
        |_| unreachable!(),
        |_| unreachable!(),
    )
}

#[test]
fn fallout_selects_one_trigger_without_drawing_for_other_spells() {
    for selected in 0..=1 {
        assert_eq!(
            selected_effect(12709, |max| {
                assert_eq!(max, 1);
                selected
            }),
            Some(selected as u8)
        );
    }
    assert_eq!(selected_effect(11637, |_| unreachable!()), None);
}

#[test]
fn scripted_areas_exclude_unrelated_effects_before_target_capping() {
    assert_eq!(source_area(10252, 0), Some([7076].as_slice()));
    assert_eq!(source_area(10258, 0), Some([10120].as_slice()));
    assert_eq!(source_area(28732, 0), Some([15953].as_slice()));
    assert_eq!(source_area(28732, 1), None);
    assert_eq!(script(28732, 0), Outcome::Continue);
    assert_eq!(script(28732, 1), Outcome::WidowsEmbrace);
    assert_eq!(
        script(19593, 0),
        Outcome::Custom(custom::Effect::EggExplosion)
    );
    assert_eq!(
        script(19593, 1),
        Outcome::Summon(summon::Summon::Wild(15964, None))
    );
    assert_eq!(script(26399, 0), Outcome::DespawnTentacles);
    assert_eq!(script(26399, 1), Outcome::DespawnTentacles);
}

#[test]
fn only_the_scripted_enrage_effect_casts_the_armor_child() {
    assert_eq!(script(5229, 0), Outcome::Continue);
    assert_eq!(script(5229, 1), Outcome::Custom(custom::Effect::Enrage));
    assert_eq!(script(5229, 2), Outcome::Continue);
}

#[test]
fn summons_keep_the_parent_and_child_roles_distinct() {
    assert_eq!(script(26524, 0), Outcome::SandTrap);
    assert_eq!(script(28560, 0), Outcome::TargetSelfCast(28561));
    assert_eq!(script(25684, 0), Outcome::ManaFiends);
    assert_eq!(summon::FIENDS, [(25681, 0), (25682, 2), (25683, -2)]);
    for id in 25681..=25683 {
        assert_eq!(
            script(id, 0),
            Outcome::Summon(summon::Summon::Guardian(15527))
        );
    }
    for id in 15092..=15094 {
        assert_eq!(
            script(id, 0),
            Outcome::Summon(summon::Summon::Guardian(8996))
        );
    }
    assert_eq!(script(5166, 0), Outcome::Continue);
    assert_eq!(script(5166, 1), Outcome::HarvestEgg);
    assert_eq!(script(5166, 2), Outcome::HarvestEgg);
}

#[test]
fn harvest_skips_the_roll_if_an_earlier_summon_is_nearby() {
    assert!(!summon::hatch(true, |_| unreachable!()));
    assert!(summon::hatch(false, |max| {
        assert_eq!(max, 99);
        19
    }));
    assert!(!summon::hatch(false, |_| 20));
}
