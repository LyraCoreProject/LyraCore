//! vmangos Spell::CheckCast and Spell::EffectDispel.
use std::collections::{BTreeMap, BTreeSet};

use spacetimedb::ReducerContext;

use super::{
    auras_on, formulas::dispel_category_matches, tables::Shed, AuraProjections, CastRefusalReason,
    DISPEL_MAGIC, DISPEL_POISON,
};
use crate::{game_spell, game_spell_effect, game_world_entity, Aura, Spell, WorldEntity};

const SPELLMOD_RESIST_DISPEL_CHANCE: i32 = 28;

fn attempts_dispel(spell: &Spell, roll: impl FnOnce(u32) -> u32) -> bool {
    let shield_slam = spell.family_name == 4 && spell.family_flags & (1 << 32) != 0;
    !shield_slam || roll(99) < 50
}

fn spellstone(spell: &Spell) -> bool {
    spell.family_name == 5 && spell.family_flags & (1 << 17) != 0
}

struct DispelTarget {
    friendly: bool,
    hostile_charm: Option<u32>,
    originally_friendly: bool,
}

impl DispelTarget {
    fn new(ctx: &ReducerContext, caster: &WorldEntity, target: &WorldEntity) -> Self {
        let friendly = matches!(
            crate::combat::relation(ctx, target, caster),
            crate::combat::Relation::SelfUnit | crate::combat::Relation::Friendly
        );
        // A hostile charm can conceal the target's original friendship with the dispeller.
        let charm = super::charm::held(ctx, target.guid).filter(|hold| {
            !friendly
                && ctx
                    .db
                    .game_spell_effect()
                    .by_spell()
                    .filter(&hold.spell_id)
                    .any(|effect| super::charm::is_charm_effect(&effect))
        });
        Self {
            friendly,
            hostile_charm: charm.as_ref().map(|hold| hold.spell_id),
            originally_friendly: charm.is_some_and(|hold| {
                crate::faction::is_friendly(ctx, hold.own_faction, caster.faction_template)
            }),
        }
    }

    fn is_hostile_charm(&self, spell: &Spell) -> bool {
        matches!(spell.dispel_type, DISPEL_MAGIC | DISPEL_POISON)
            && self.hostile_charm == Some(spell.spell_id)
    }

    fn eligible(&self, spell: &Spell, category: i32, ignore_faction: bool) -> bool {
        dispel_category_matches(category, spell.dispel_type)
            && (ignore_faction
                || !matches!(spell.dispel_type, DISPEL_MAGIC | DISPEL_POISON)
                || spell.negative() == self.friendly
                || (self.originally_friendly && self.is_hostile_charm(spell)))
    }
}

/// SpellEntry::IsPositiveEffect resolves TARGET_UNIT dispels against the actual
/// unit. Use that direction for faction checks, hit rolls, reflection and PvP.
pub(super) fn directed(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    target_guid: u64,
    spell: &super::LoadedSpell,
) -> Option<super::LoadedSpell> {
    use lyracore_shared::spell::taxonomy::{E_DISPEL, T_TARGET_ALLY, T_TARGET_ANY, T_TARGET_ENEMY};
    let flexible = |e: &crate::SpellEffect| e.kind == E_DISPEL && e.target == T_TARGET_ANY;
    if !spell.effects.iter().any(flexible) {
        return None;
    }
    let direction = if target_guid == 0 || target_guid == caster.guid {
        T_TARGET_ALLY
    } else {
        let target = ctx.db.game_world_entity().guid().find(target_guid)?;
        if let Some(charm) = super::charm::held(ctx, target_guid) {
            // The current hostile faction must not prevent removal of a friend's charm.
            if crate::faction::is_friendly(ctx, charm.own_faction, caster.faction_template) {
                return None;
            }
            T_TARGET_ENEMY
        } else if crate::combat::relation(ctx, caster, &target) == crate::combat::Relation::Friendly
        {
            T_TARGET_ALLY
        } else {
            T_TARGET_ENEMY
        }
    };
    let mut effects = spell.effects.clone();
    for effect in effects.iter_mut().filter(|e| flexible(e)) {
        effect.target = direction;
    }
    Some(super::LoadedSpell {
        header: spell.header.clone(),
        effects,
    })
}

fn poison_too_strong(dispel: u32, aura: &Spell) -> bool {
    let limit = match dispel {
        7932 => 25,
        7933 => 35,
        23786 => 60,
        _ => return false,
    };
    aura.dispel_type == DISPEL_POISON && aura.spell_level > limit
}

pub(crate) fn check_dispel_target(
    ctx: &ReducerContext,
    caster: &WorldEntity,
    target: &WorldEntity,
    dispel: &super::LoadedSpell,
) -> Result<(), CastRefusalReason> {
    let policy = DispelTarget::new(ctx, caster, target);
    if !policy.friendly
        && super::school_immunity::immune_to_school(ctx, target, dispel.header.school_mask)
    {
        return Err(CastRefusalReason::NothingToDispel);
    }
    // CheckCast stops at the first eligible spell in the spell-id ordered holder map.
    let spells = ctx.db.game_spell();
    let ids: BTreeSet<_> = auras_on(ctx, target.guid)
        .map(|aura| aura.spell_id)
        .collect();
    for id in ids {
        let Some(spell) = spells.spell_id().find(id) else {
            continue;
        };
        if dispel
            .effects
            .iter()
            .any(|effect| policy.eligible(&spell, effect.p0, false))
        {
            return if poison_too_strong(dispel.header.spell_id, &spell) {
                Err(CastRefusalReason::TargetLevelTooHigh)
            } else {
                Ok(())
            };
        }
    }
    Err(CastRefusalReason::NothingToDispel)
}

fn resistance(ctx: &ReducerContext, caster_guid: u64, spell: &Spell) -> u32 {
    let entities = ctx.db.game_world_entity();
    let Some(caster) = entities.guid().find(caster_guid) else {
        return 0;
    };
    let Some(owner) = super::spell_modifier::modifier_owner(ctx, &caster) else {
        return 0;
    };
    super::spell_modified_value(ctx, owner, SPELLMOD_RESIST_DISPEL_CHANCE, spell, 0)
}

struct Holder {
    rows: Vec<Aura>,
    remaining: u8,
    successes: u8,
    resist: u32,
}

// Each holder gets one place in the draw regardless of its stack size. Even a
// resisted attempt spends one of its available stacks for this effect only.
fn select(
    holders: &mut [Holder],
    mut priority: Option<usize>,
    points: i32,
    mut roll: impl FnMut(u32) -> u32,
) -> (Vec<usize>, Vec<usize>) {
    let mut successes = Vec::new();
    let mut failures = Vec::new();
    let mut pool: Vec<_> = (0..holders.len()).collect();
    let attempts = if points == 0 { 1 } else { points };
    for _ in 0..attempts {
        if pool.is_empty() {
            break;
        }
        let index = priority
            .take()
            .unwrap_or_else(|| roll(pool.len() as u32 - 1) as usize);
        let selected = pool[index];
        let holder = &mut holders[selected];
        holder.remaining -= 1;
        if holder.remaining == 0 {
            pool.remove(index);
        }
        if roll(99) >= holder.resist {
            // Each holder is logged once, in order of its first successful draw.
            if holder.successes == 0 {
                successes.push(selected);
            }
            holder.successes += 1;
        } else {
            failures.push(selected);
        }
    }
    (successes, failures)
}

pub(crate) fn dispel_target(
    ctx: &ReducerContext,
    caster_guid: u64,
    target_guid: u64,
    dispel: &Spell,
    category: i32,
    points: i32,
    reflected: bool,
) -> (u32, Vec<u32>) {
    let entities = ctx.db.game_world_entity();
    let (Some(caster), Some(target)) = (
        entities.guid().find(caster_guid),
        entities.guid().find(target_guid),
    ) else {
        return (0, Vec::new());
    };
    let roll = |maximum| super::rolls::integer_roll(ctx, target_guid, maximum);
    if !attempts_dispel(dispel, roll) {
        return (0, Vec::new());
    }
    let mut policy = DispelTarget::new(ctx, &caster, &target);
    // A reflected Purge still strips buffs when it lands on its own caster.
    policy.friendly &= !reflected;
    let ignore_faction = spellstone(dispel);
    let mut groups = BTreeMap::<_, Vec<Aura>>::new();
    for aura in auras_on(ctx, target_guid) {
        groups
            .entry((aura.spell_id, aura.caster_guid))
            .or_default()
            .push(aura);
    }
    let mut holders = Vec::new();
    let mut priority = None;
    for ((id, source), rows) in groups {
        let Some(spell) = ctx.db.game_spell().spell_id().find(id) else {
            continue;
        };
        // EffectDispel bypasses polarity for hostile charms. CheckCast above only
        // admits a harmful charm on its own if the original faction was friendly.
        let charm = !ignore_faction && policy.is_hostile_charm(&spell);
        if !policy.eligible(&spell, category, ignore_faction || charm) {
            continue;
        }
        if charm && policy.originally_friendly {
            priority = Some(holders.len());
        }
        holders.push(Holder {
            remaining: rows[0].stacks.max(1),
            rows,
            successes: 0,
            resist: resistance(ctx, source, &spell),
        });
    }
    let (successes, failures) = select(&mut holders, priority, points, roll);
    let failed = failures
        .into_iter()
        .map(|i| holders[i].rows[0].spell_id)
        .collect();
    let spells = successes
        .iter()
        .map(|&i| holders[i].rows[0].spell_id)
        .collect();
    let removed = remove_stacks(
        ctx,
        target_guid,
        Shed::Dispel,
        successes.into_iter().map(|i| {
            let holder = &mut holders[i];
            (holder.successes, std::mem::take(&mut holder.rows))
        }),
    );
    crate::native::aura::dispel_log(ctx, caster_guid, target_guid, spells, true);
    (removed, failed)
}

/// Unit::RemoveAuraHolderFromStack for a trinket proc. All effects lose one stack together.
pub(super) fn consume_stack(ctx: &ReducerContext, target: u64, spell: u32) {
    let rows = auras_on(ctx, target)
        .filter(|a| a.spell_id == spell)
        .collect();
    remove_stacks(ctx, target, Shed::Removal, [(1, rows)]);
}

fn remove_stacks(
    ctx: &ReducerContext,
    target_guid: u64,
    cause: Shed,
    holders: impl IntoIterator<Item = (u8, Vec<Aura>)>,
) -> u32 {
    let mut removed = 0;
    let mut depleted = Vec::new();
    let mut projections = AuraProjections::default();
    for (count, rows) in holders {
        if count == 0 || rows.is_empty() {
            continue;
        }
        removed += u32::from(count);
        for mut row in rows {
            if row.stacks <= count {
                depleted.push(row);
            } else {
                row.stacks -= count;
                projections = projections.union(AuraProjections::for_effect(
                    row.spell_id,
                    row.eff_kind,
                    row.eff_p0,
                    row.eff_p1,
                ));
                row.update(ctx);
            }
        }
    }
    super::tables::shed(ctx, depleted, cause);
    projections.refresh(ctx, target_guid);
    removed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn holder(stacks: u8, resist: u32) -> Holder {
        Holder {
            rows: Vec::new(),
            remaining: stacks,
            successes: 0,
            resist,
        }
    }

    #[test]
    fn anti_venom_checks_the_poison_spell_level_against_its_rank() {
        let mut aura = Spell::blank(1, "Poison");
        for (rank, limit) in [(7932, 25), (7933, 35), (23786, 60)] {
            aura.dispel_type = DISPEL_POISON;
            aura.spell_level = limit;
            assert!(!poison_too_strong(rank, &aura));
            aura.spell_level += 1;
            assert!(poison_too_strong(rank, &aura));
            assert!(!poison_too_strong(1, &aura));
            aura.dispel_type = DISPEL_MAGIC;
            assert!(!poison_too_strong(rank, &aura));
        }
    }

    #[test]
    fn zero_points_draws_one_holder_without_weighting_stacks() {
        let mut holders = [holder(5, 0), holder(1, 0)];
        let mut draws = [(1, 1), (99, 0)].into_iter();
        select(&mut holders, None, 0, |max| {
            let (expected, draw) = draws.next().unwrap();
            assert_eq!(max, expected);
            draw
        });
        assert_eq!(holders[0].successes, 0);
        assert_eq!(holders[1].successes, 1);
    }

    #[test]
    fn dispel_logs_each_holder_once_and_every_resisted_attempt_in_draw_order() {
        let mut holders = [holder(2, 100), holder(2, 0), holder(1, 0)];
        let mut draws = [2, 1, 0, 1, 1, 1, 1, 1, 0, 1].into_iter();
        let (successes, failures) = select(&mut holders, None, 5, |_| draws.next().unwrap());
        assert_eq!(successes, [2, 1]);
        assert_eq!(failures, [0, 0]);
    }

    #[test]
    fn a_resist_spends_an_attempt_and_the_same_stack_cannot_be_retried() {
        let mut holders = [holder(3, 50)];
        let mut draws = [0, 49, 0, 50, 0, 99].into_iter();
        select(&mut holders, None, 10, |_| draws.next().unwrap());
        assert_eq!(holders[0].successes, 2);
        assert_eq!(holders[0].remaining, 0);
    }

    #[test]
    fn a_friendly_units_charm_has_priority_for_only_the_first_attempt() {
        let policy = DispelTarget {
            friendly: false,
            hostile_charm: Some(42),
            originally_friendly: true,
        };
        let mut charm = Spell::blank(42, "Charm");
        charm.dispel_type = DISPEL_MAGIC;
        charm.is_negative = true;
        assert!(policy.eligible(&charm, 1, false));
        assert!(!policy.eligible(&charm, 4, false));
        let mut holders = [holder(1, 0), holder(2, 100)];
        select(&mut holders, Some(1), 2, |_| 0);
        assert_eq!(holders[0].successes, 1);
        assert_eq!(holders[1].remaining, 1);
        assert_eq!(holders[1].successes, 0);
    }

    #[test]
    fn spellstone_ignores_polarity_and_shield_slam_uses_the_high_family_word() {
        let policy = DispelTarget {
            friendly: true,
            hostile_charm: None,
            originally_friendly: false,
        };
        let mut spell = Spell::blank(1, "Spellstone");
        spell.family_name = 5;
        spell.family_flags = 1 << 17;
        let mut aura = Spell::blank(2, "Magic");
        aura.dispel_type = DISPEL_MAGIC;
        assert!(!policy.eligible(&aura, 1, false));
        assert!(policy.eligible(&aura, 1, spellstone(&spell)));
        aura.is_negative = true;
        assert!(policy.eligible(&aura, 1, spellstone(&spell)));
        spell.family_flags = 1 << 32;
        assert!(attempts_dispel(&spell, |_| unreachable!()));
        spell.family_name = 4;
        assert!(attempts_dispel(&spell, |_| 49));
        assert!(!attempts_dispel(&spell, |_| 50));
        assert!(!spellstone(&spell));
    }
}
