use spacetimedb::ReducerContext;

use crate::spell::{SpellCastEventKind, StrikeSwingReport};
use crate::{game_global_cooldown, game_spell, game_spell_effect, game_world_entity, WorldEntity};
use crate::{Spell, SpellCastEvent, SpellEffect};

#[derive(Clone, Copy)]
pub(crate) struct QueuedStrike {
    pub(crate) damage: QueuedStrikeDamage,
    pub(crate) spell: super::DeliveredSpell,
}

#[derive(Clone, Copy, Default)]
pub(crate) struct QueuedStrikeDamage {
    pub(crate) bonus: u32,
    pub(crate) mod_flat: i32,
    pub(crate) mod_pct: i32,
    pub(crate) crit_mods: (i32, i32),
}

pub(crate) fn queue(ctx: &ReducerContext, unit_guid: u64, spell_id: u32) {
    if let Some(mut unit) = ctx.db.game_world_entity().guid().find(unit_guid) {
        if unit.next_swing_spell != 0 {
            // An effect can also write the slot without starting a cooldown.
            release_global(ctx, &unit, End::Consumed);
        }
        unit.next_swing_spell = spell_id;
        unit.update(ctx);
    }
}

/// Drops the queued strike on an entity the caller is about to write.
pub(crate) fn forget(unit: &mut WorldEntity) {
    unit.next_swing_spell = 0;
}

enum End {
    Consumed,
    Interrupted,
}

// Spell::cancel resets the GCD while preparing. The original timer can expire
// before the swing, so the current category may already belong to another cast.
fn release_global(ctx: &ReducerContext, unit: &WorldEntity, end: End) {
    if !lyracore_shared::guid::is_unit(unit.guid) {
        return;
    }
    let cooldowns = ctx.db.game_global_cooldown();
    let owned = cooldowns
        .by_caster_category()
        .filter(&unit.guid)
        .find(|row| row.queued_melee_spell == unit.next_swing_spell);
    if let Some(mut row) = owned {
        match end {
            End::Interrupted => {
                cooldowns.id().delete(row.id);
            }
            End::Consumed => {
                row.queued_melee_spell = 0;
                cooldowns.id().update(row);
            }
        }
    }
}

pub(crate) fn clear(ctx: &ReducerContext, guid: u64) {
    if let Some(unit) = crate::pass::unit(ctx, guid).filter(|unit| unit.next_swing_spell != 0) {
        let mut unit = std::rc::Rc::unwrap_or_clone(unit);
        release_global(ctx, &unit, End::Consumed);
        forget(&mut unit);
        unit.update(ctx);
    }
}

/// The cost the attacker pays when the swing fires, even on a miss; `None` swings white.
pub(crate) fn charge(
    ctx: &ReducerContext,
    attacker: &WorldEntity,
    queued_spell: u32,
    strike: Option<&Spell>,
) -> Option<u32> {
    let Some(strike) = strike.filter(|strike| attacker.pays_cost_in(strike.power_type)) else {
        return Some(0);
    };
    let mut payer = ctx.db.game_world_entity().guid().find(attacker.guid)?;
    let cost = crate::spell::spell_cost(ctx, &payer, strike);
    if payer.refuses_short_cost_in(strike.power_type)
        && payer.spendable_power(strike.power_type) < cost
    {
        SpellCastEvent::insert(
            ctx,
            SpellCastEvent {
                is_interrupted: true,
                failure_reason: crate::spell::CAST_FAIL_NO_POWER,
                ..SpellCastEvent::signal_at(
                    ctx,
                    attacker,
                    queued_spell,
                    SpellCastEventKind::Interrupt,
                )
            },
        );
        return None;
    }
    crate::spell::charge_spell_cost(ctx, &mut payer, strike, cost);
    payer.update(ctx);
    Some(cost)
}

const SPELL_ATTR_ON_NEXT_SWING_NO_DAMAGE: u32 = 0x4;

/// vmangos Spell::SendMeleeAttackingStateUpdate hides the swing's damage behind this attribute.
pub(crate) fn swing_report(strike: Option<&Spell>) -> StrikeSwingReport {
    if strike.is_some_and(|strike| strike.attributes & SPELL_ATTR_ON_NEXT_SWING_NO_DAMAGE != 0) {
        StrikeSwingReport::WithoutDamage
    } else {
        StrikeSwingReport::WithDamage
    }
}

pub(crate) fn damage(
    ctx: &ReducerContext,
    attacker: &WorldEntity,
    strike: &Spell,
) -> QueuedStrikeDamage {
    let (mod_flat, mod_pct) =
        crate::spell::spell_mod(ctx, attacker.guid, crate::spell::SPELLMOD_OP_DAMAGE, strike);
    QueuedStrikeDamage {
        bonus: crate::spell::bonuses::weapon_strike_bonus(
            ctx,
            attacker,
            crate::items::equip_slot::MAINHAND,
            bonus(ctx, attacker, strike) as f32,
        ) as u32,
        mod_flat,
        mod_pct,
        crit_mods: crate::spell::spell_mod(ctx, attacker.guid, 15, strike),
    }
}

// vmangos interrupts a form-bound queued strike whenever its form is lost, even for a sibling form.
pub(crate) fn interrupt_form_bound(ctx: &ReducerContext, unit: &WorldEntity) {
    let Some(strike) = ctx.db.game_spell().spell_id().find(unit.next_swing_spell) else {
        return;
    };
    if strike.removed_on_shape_lost(crate::spell::FormRequirement::of(
        ctx,
        strike.spell_id,
        None,
    )) {
        interrupt(ctx, unit);
    }
}

// AttackStop and CMSG_CANCEL_CAST interrupt it; vmangos `Spell::cancel` reports the interruption.
pub(crate) fn interrupt_of(ctx: &ReducerContext, guid: u64) {
    if let Some(unit) = ctx.db.game_world_entity().guid().find(guid) {
        interrupt(ctx, &unit);
    }
}

pub(crate) fn interrupt(ctx: &ReducerContext, unit: &WorldEntity) {
    if unit.next_swing_spell == 0 {
        return;
    }
    let Some(mut current) = ctx.db.game_world_entity().guid().find(unit.guid) else {
        return;
    };
    if current.next_swing_spell != unit.next_swing_spell {
        return;
    }
    release_global(ctx, &current, End::Interrupted);
    forget(&mut current);
    current.update(ctx);
    if lyracore_shared::guid::is_unit(unit.guid) {
        crate::creatures::pet_spell::cast_cut_short(ctx, unit.guid);
    }
    SpellCastEvent::insert(
        ctx,
        SpellCastEvent {
            is_interrupted: true,
            failure_reason: crate::spell::CAST_FAIL_INTERRUPTED,
            ..SpellCastEvent::signal_at(
                ctx,
                unit,
                unit.next_swing_spell,
                SpellCastEventKind::Interrupt,
            )
        },
    );
}

// Spell::DoSpellHitOnUnit runs the knock back before DoAllEffectOnTarget deals damage.
// Cleave's weapon and knock back effects can select different numbers of chain targets.
pub(super) fn knock_back<'a>(
    ctx: &ReducerContext,
    attacker: &WorldEntity,
    victim: u64,
    spell: &Spell,
    hits: impl Iterator<Item = (&'a WorldEntity, super::AttackOutcome)> + Clone,
) {
    for effect in ctx
        .db
        .game_spell_effect()
        .by_spell()
        .filter(&spell.spell_id)
        .filter(|e| e.kind == lyracore_shared::spell::taxonomy::E_KNOCK_BACK)
    {
        let selected = crate::spell::select_targets(
            ctx,
            attacker.guid,
            victim,
            &effect,
            None,
            spell,
            crate::spell::Selection::default(),
        );
        for (unit, outcome) in hits.clone() {
            if !knock_back_lands(unit.guid, outcome, &selected)
                || crate::spell::is_immune_to_effect(ctx, attacker.guid, unit, spell, &effect)
            {
                continue;
            }
            let draw = crate::conformance_rolls::draw(
                ctx,
                crate::conformance_rolls::RollStream::Caster(attacker.guid),
            );
            let points = crate::spell::effect_amount(
                effect.base_points,
                effect.die_sides,
                effect.per_level,
                spell.effect_level_delta(attacker.level),
                draw,
            );
            crate::spell::knock_back::knock_back(
                ctx,
                attacker.guid,
                unit.guid,
                &effect,
                points,
                None,
            );
        }
    }
}

fn knock_back_lands(unit: u64, outcome: super::AttackOutcome, selected: &[u64]) -> bool {
    !outcome.refuses_spell() && selected.contains(&unit)
}

fn bonus(ctx: &ReducerContext, attacker: &WorldEntity, strike: &Spell) -> u32 {
    let Some(effect) = ctx
        .db
        .game_spell_effect()
        .by_spell()
        .filter(&strike.spell_id)
        .find(|e| e.kind == crate::spell::E_NEXT_SWING)
    else {
        return 0;
    };
    bonus_points(&effect, strike, attacker.level, ctx.random::<u32>())
}

fn bonus_points(effect: &SpellEffect, strike: &Spell, attacker_level: u32, roll: u32) -> u32 {
    crate::spell::effect_amount(
        effect.base_points,
        effect.die_sides,
        effect.per_level,
        strike.effect_level_delta(attacker_level),
        roll,
    )
    .max(0) as u32
}

#[cfg(test)]
mod tests {
    use super::bonus_points;

    #[test]
    fn cleave_knocks_back_only_selected_units_whose_swing_landed() {
        use crate::combat::AttackOutcome::*;
        let lands = |guid, hit| super::knock_back_lands(guid, hit, &[11, 12]);
        assert!(lands(11, Normal));
        assert!(lands(12, Crit));
        assert!(!lands(13, Normal));
        for avoided in [Miss, Resist, Dodge, Parry, Immune, Evade, Block] {
            assert!(!lands(11, avoided));
        }
    }
    use crate::{Spell, SpellEffect};

    fn bonus(base_points: i32, die_sides: i32, per_level: f32) -> crate::SpellEffect {
        crate::SpellEffect {
            base_points,
            die_sides,
            per_level,
            ..SpellEffect::blank(1, 0)
        }
    }

    fn strike(spell_level: u8) -> crate::Spell {
        crate::Spell {
            spell_level,
            ..Spell::blank(1, "Strike")
        }
    }

    #[test]
    fn heroic_strike_rank_one_adds_its_flat_eleven() {
        assert_eq!(bonus_points(&bonus(11, 1, 0.0), &strike(1), 60, 7), 11);
    }

    #[test]
    fn a_creature_strike_scales_with_the_attacker_level() {
        // Strike 11976: 5 points plus 1.5 per level above 1; level 60 adds 5 + 88.
        assert_eq!(bonus_points(&bonus(5, 1, 1.5), &strike(1), 60, 0), 93);
    }
}
