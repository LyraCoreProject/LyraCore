//! Encounter SpellScript checks shared by instant casts and projectiles.

/// vmangos OnCheckTarget runs after the target cap and before the unit's hit roll.
pub(super) fn accepts_target(
    spell: u32,
    has_aura: impl Fn(u32) -> bool,
    stealthed: impl FnOnce() -> bool,
) -> bool {
    match spell {
        22247 => !stealthed(),                         // Suppression Aura
        27831 => has_aura(27825),                      // Shadow Bolt Volley requires Shadow Mark.
        29484 => !has_aura(17624) && !has_aura(28622), // Web Spray
        _ => true,
    }
}

fn is_meteor(spell: u32) -> bool {
    matches!(spell, 24340 | 26558 | 28884 | 26789)
}

/// Meteor and Shard of the Fallen Star split the rolled damage once per cast.
/// Spell::AddUnitTarget sets the effect bit even on a miss, unless the effect is immune.
pub(super) fn split_meteor(
    spell: u32,
    index: u8,
    points: i32,
    targets: &super::resolve::TargetAdmissions,
    mut effect_immune: impl FnMut(u64) -> bool,
) -> i32 {
    if index != 0 || !is_meteor(spell) {
        return points;
    }
    let mut count = 0;
    for (&(effect, guid), admission) in targets {
        if effect != index {
            continue;
        }
        // Whole-spell immunity skips the ordinary effect immunity check.
        let immune = match admission {
            Some((_, immune)) => *immune,
            None => effect_immune(guid),
        };
        if !immune {
            count += 1;
        }
    }
    points / count.max(1)
}

/// vmangos OnEffectExecute replaces the first effect's points before spell bonuses.
/// A zero replacement leaves no damage for CalculateSpellDamage to scale.
pub(super) fn damage_points(
    spell: u32,
    index: u8,
    points: i32,
    has_aura: impl Fn(u32) -> bool,
    health: impl FnOnce() -> Option<(u32, u32)>,
) -> Option<i32> {
    if index != 0 {
        return None;
    }
    match spell {
        _ if is_meteor(spell) => Some(points),
        23206 if has_aura(20190) => Some(points / 4), // Simone vs Aspect of the Wild rank 2
        27812 if has_aura(28410) => Some(0),          // Void Blast vs Chains of Kel'Thuzad
        28062 if has_aura(28059) => Some(0),          // Positive Charge
        28085 if has_aura(28084) => Some(0),          // Negative Charge
        25599 => {
            // Thundercrash
            let (current, _) = health()?;
            Some((current / 2).max(200) as i32)
        }
        28375 => {
            // Decimate
            let (current, max) = health()?;
            Some((current.saturating_sub((max as f32 * 0.05) as u32) as i32).max(0))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn meteor_splits_only_among_targets_carrying_effect_zero() {
        use crate::combat::AttackOutcome::{Miss, Normal};
        let targets = [
            ((0, 1), Some((Normal, false))),
            ((0, 2), Some((Miss, false))),
            ((0, 3), Some((Normal, true))),
            ((1, 4), Some((Normal, false))),
            ((0, 5), None),
            ((0, 6), None),
        ]
        .into_iter()
        .collect();
        let split = |spell, index| split_meteor(spell, index, 101, &targets, |guid| guid == 6);
        for spell in [24340, 26558, 28884, 26789] {
            assert_eq!(split(spell, 0), 33);
            assert_eq!(split(spell, 1), 101);
            assert_eq!(damage_points(spell, 0, 0, |_| false, || None), Some(0));
        }
        assert_eq!(split(1, 0), 101);
    }

    #[test]
    fn encounter_filters_check_the_target_before_hit_rolls() {
        for (spell, aura, accepts) in [
            (27831, 27825, true),
            (27831, 0, false),
            (29484, 17624, false),
            (29484, 28622, false),
            (29484, 27825, true),
        ] {
            assert_eq!(accepts_target(spell, |id| id == aura, || false), accepts);
        }
        assert!(!accepts_target(22247, |_| false, || true));
        assert!(accepts_target(22247, |_| false, || false));
        assert!(accepts_target(1, |_| true, || true));
    }

    #[test]
    fn only_the_matching_aura_changes_the_first_damage_effect() {
        for (spell, aura, other, expected) in [
            (28062, 28059, 28084, 0),
            (28085, 28084, 28059, 0),
            (27812, 28410, 28059, 0),
            (23206, 20190, 20043, 25),
        ] {
            let adjust = |index, held| damage_points(spell, index, 103, |id| id == held, || None);
            assert_eq!(adjust(0, aura), Some(expected));
            assert_eq!(adjust(0, other), None);
            assert_eq!(adjust(1, aura), None);
        }
    }

    #[test]
    fn decimate_preserves_five_percent_and_thundercrash_has_a_damage_floor() {
        let adjust =
            |spell, current| damage_points(spell, 0, 7, |_| false, || Some((current, 1019)));
        assert_eq!(adjust(28375, 49), Some(0));
        assert_eq!(adjust(28375, 50), Some(0));
        assert_eq!(adjust(28375, 501), Some(451));
        assert_eq!(adjust(25599, 80), Some(200));
        assert_eq!(adjust(25599, 501), Some(250));
    }
}
