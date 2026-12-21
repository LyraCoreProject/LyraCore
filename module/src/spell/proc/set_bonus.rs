//! Unit::HandleDummyAuraProc in vmangos d9173eca, src/game/UnitAuraProcHandler.cpp.
//! The holder's imported proc event supplies the roll, family mask and hit result.
use super::*;
use lyracore_shared::spell::taxonomy::{
    A_MANA_REGEN_INTERRUPT, SPELL_FAMILY_DRUID, SPELL_FAMILY_ROGUE,
};

pub(super) fn on_heal(row: &Aura) -> bool {
    row.eff_kind == A_FLAG && matches!(row.spell_id, 26169 | 28719 | 28789 | 28809)
}

pub(super) fn handles(row: &Aura) -> bool {
    on_heal(row) || (row.eff_kind == A_FLAG && matches!(row.spell_id, 23582 | 28764))
}

fn mage_armor(spell: &Spell) -> bool {
    // SpellClassMask.h CF_MAGE_MAGE_ARMOR
    spell.family_name == 3 && spell.family_flags & (1 << 28) != 0
}

fn ward(school_mask: u8) -> Option<u32> {
    match school_mask.trailing_zeros() {
        2 => Some(28765), // Fire
        3 => Some(28768), // Nature
        4 => Some(28766), // Frost
        5 => Some(28769), // Shadow
        6 => Some(28770), // Arcane
        _ => None,
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Reward {
    Wearer(u32, i32),
    Recipient(u32),
}

// Query only the extra input needed by the selected bonus.
fn reward(
    aura: (u8, u32),
    hit: &ProcHit,
    effect_zero: impl FnOnce(u32) -> bool,
    has_mage_armor: impl FnOnce() -> bool,
    base_cost: impl FnOnce(u32) -> Option<u32>,
    recipient_class: impl FnOnce() -> Option<u8>,
) -> Option<Reward> {
    match aura {
        // The triggered Vanish shares the mask, but has no effect zero.
        (SPELL_FAMILY_ROGUE, 23582) => {
            effect_zero(hit.spell?.spell_id).then_some(Reward::Recipient(23583))
        }
        // Adaptive Warding itself belongs to SPELLFAMILY_GENERIC.
        (0, 28764) => {
            let id = ward(hit.spell?.school_mask)?;
            has_mage_armor().then_some(Reward::Wearer(id, 0))
        }
        (SPELL_FAMILY_PRIEST, 26169) => {
            let heal = (hit.amount as f32 * 0.1) as i32;
            (heal > 0).then_some(Reward::Wearer(26170, heal))
        }
        (SPELL_FAMILY_PRIEST, 28809) => Some(Reward::Recipient(28810)),
        (SPELL_FAMILY_DRUID, 28719) => {
            let cost = base_cost(hit.spell?.spell_id)?;
            Some(Reward::Wearer(28742, (u64::from(cost) * 30 / 100) as i32))
        }
        (10, 28789) => Some(Reward::Recipient(match recipient_class()? {
            2 | 5 | 7 | 11 => 28795,
            8 | 9 => 28793,
            3 | 4 => 28791,
            1 => 28790,
            _ => return None,
        })),
        _ => None,
    }
}

pub(super) fn fire(
    ctx: &ReducerContext,
    row: &Aura,
    family: u8,
    other: u64,
    hit: &ProcHit,
) -> AuraProc {
    let Some(reward) = reward(
        (family, row.spell_id),
        hit,
        |id| {
            ctx.db
                .game_spell_effect()
                .id()
                .find(lyracore_package_delta::packed_spell_effect_id(id, 0))
                .is_some()
        },
        || {
            auras_on(ctx, row.target_guid).any(|aura| {
                aura.eff_kind == A_MANA_REGEN_INTERRUPT
                    && triggering_spell(ctx, aura.spell_id)
                        .as_ref()
                        .is_some_and(mage_armor)
            })
        },
        |id| triggering_spell(ctx, id).map(|spell| spell.cost),
        || {
            ctx.db
                .game_world_entity()
                .guid()
                .find(other)
                .map(|unit| unit.class())
        },
    ) else {
        return AuraProc::Failed;
    };
    let owner = row.target_guid;
    let raising = hit.spell.map_or(0, |s| s.spell_id);
    let fired = match reward {
        Reward::Recipient(id) => {
            (other == owner || living(ctx, other)) && cast_proc(ctx, row, id, other, raising)
        }
        Reward::Wearer(id, 0) => cast_proc(ctx, row, id, owner, raising),
        Reward::Wearer(id, amount) => {
            let request = CastRequest::new(owner, id, row.level, owner);
            let origin = CastOrigin::AuraTriggered {
                source_spell: row.spell_id,
                raising_spell: raising,
                added_points: 0,
            };
            trigger_procced_spell(ctx, row, id, owner, || {
                crate::spell::cast::resolve::custom_cast(ctx, request, origin, amount).is_ok()
            })
        }
    };
    if fired {
        AuraProc::Fired
    } else {
        AuraProc::Failed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spell::proc::tests::melee_hit;
    use Reward::{Recipient, Wearer};

    #[test]
    fn clean_escape_requires_the_main_vanish_effect() {
        let mut vanish = LoadedSpell {
            header: Spell::blank(1856, "Vanish"),
            effects: vec![SpellEffect::blank(1856, 0)],
        };
        vanish.header.family_name = SPELL_FAMILY_ROGUE;
        vanish.header.family_flags = 0x800;
        assert!(crate::spell::sanctuary::is_vanish(&vanish.header));
        let (dealer_bits, victim_bits) =
            no_damage_bits(&Hit::spell(HitSource::Spell, 1856, false), &vanish, false);
        let mut hit = ProcHit {
            dealer_bits,
            victim_bits,
            spell: Some(TriggeringSpell::of(&vanish.header)),
            amount: 0,
            ..melee_hit()
        };
        let profile = ProcProfile {
            flags: PROC_FLAG_DEAL_HELPFUL_ABILITY,
            family_name: SPELL_FAMILY_ROGUE,
            family_flags: 0x800,
            chance: 100,
            ..ProcProfile::default()
        };
        assert!(decide(&profile, ProcSide::Dealer, &hit, 0, 0).is_some());
        let escape = |hit: &ProcHit| {
            reward(
                (8, 23582),
                hit,
                |id| id == 1856,
                || false,
                |_| None,
                || None,
            )
        };
        assert_eq!(escape(&hit), Some(Recipient(23583)));
        hit.spell.as_mut().unwrap().spell_id = 18461;
        assert_eq!(escape(&hit), None);
        hit.spell = None;
        assert_eq!(escape(&hit), None);
    }

    #[test]
    fn adaptive_warding_needs_mage_armor_and_uses_the_first_school() {
        let mut armor = Spell::blank(6117, "Mage Armor");
        armor.family_name = 3;
        assert!(!mage_armor(&armor));
        armor.family_flags = 1 << 28;
        assert!(mage_armor(&armor));
        armor.family_name = 6;
        assert!(!mage_armor(&armor));
        let ward_for = |mask, armored| {
            let mut spell = Spell::blank(1, "Incoming");
            spell.school_mask = mask;
            let hit = ProcHit {
                spell: Some(TriggeringSpell::of(&spell)),
                ..melee_hit()
            };
            reward((0, 28764), &hit, |_| false, || armored, |_| None, || None)
        };
        assert_eq!(ward_for(4, false), None);
        for mask in [0, 1, 2, 5, 6] {
            assert_eq!(ward_for(mask, true), None);
        }
        for (mask, id) in [
            (4, 28765),
            (8, 28768),
            (16, 28766),
            (32, 28769),
            (64, 28770),
            (20, 28765),
        ] {
            assert_eq!(ward_for(mask, true), Some(Wearer(id, 0)));
        }
    }

    fn heal(aura: (u8, u32), amount: u32, cost: u32, class: u8) -> Option<Reward> {
        let id = match aura.0 {
            6 => 2060,
            7 => 5185,
            10 => 635,
            _ => unreachable!(),
        };
        let hit = ProcHit {
            dealer_bits: PROC_FLAG_DEAL_HELPFUL_SPELL,
            spell: Some(TriggeringSpell::of(&Spell::blank(id, "Heal"))),
            amount,
            ..melee_hit()
        };
        reward(
            aura,
            &hit,
            |_| false,
            || false,
            |id| (id == 5185).then_some(cost),
            || Some(class),
        )
    }

    #[test]
    fn oracle_heals_the_wearer_for_a_truncated_tenth_and_skips_zero() {
        assert_eq!(heal((6, 26169), 9, 100, 1), None);
        assert_eq!(heal((6, 26169), 119, 100, 1), Some(Wearer(26170, 11)));
    }

    #[test]
    fn dreamwalker_refunds_thirty_percent_of_healing_touch_base_cost() {
        assert_eq!(heal((7, 28719), 999, 103, 1), Some(Wearer(28742, 30)));
        assert_eq!(heal((7, 28719), 999, 0, 1), Some(Wearer(28742, 0)));
    }

    #[test]
    fn holy_power_uses_the_heal_recipients_class() {
        for (class, id) in [
            (1, 28790),
            (2, 28795),
            (3, 28791),
            (4, 28791),
            (5, 28795),
            (7, 28795),
            (8, 28793),
            (9, 28793),
            (11, 28795),
        ] {
            assert_eq!(heal((10, 28789), 100, 0, class), Some(Recipient(id)));
        }
        assert_eq!(heal((10, 28789), 100, 0, 0), None);
    }

    #[test]
    fn vestments_of_faith_blesses_the_greater_heal_recipient() {
        assert_eq!(heal((6, 28809), 100, 0, 1), Some(Recipient(28810)));
        assert_eq!(heal((7, 28809), 100, 0, 1), None);
    }
}
