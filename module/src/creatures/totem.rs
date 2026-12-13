//! vmangos Totem::Summon and TotemAI. Passive spells live on the Aura clock.
use lyracore_shared::constants::creature_traits;
use lyracore_shared::spell::taxonomy::{A_PERIODIC_SELF_TRIGGER, E_TRIGGER, KIND_AURA_BIT, T_SELF};
use spacetimedb::{table, ReducerContext, Table};

use super::{spawn::CreatureTemplate, TickScope};
use crate::spell::{CastRequest, CreatureSpellCasterAdmission, LoadedSpell};
use crate::{game_melee_attack, game_world_entity, SpellEffect, WorldEntity};

#[table(accessor = game_active_totem)]
pub struct ActiveTotem {
    #[primary_key]
    pub creature_guid: u64,
    pub spell_id: u32,
    pub victim: u64,
}

crate::outside_table_catalog!(game_active_totem);

pub(super) fn forget(ctx: &ReducerContext, guid: u64) {
    ctx.db.game_active_totem().creature_guid().delete(guid);
}

// The importer keeps the amplitude and child spell on E_TRIGGER. Only change the
// totem's copy, so other casters of instant triggers keep their usual dispatch.
fn prepare_pulses(effects: &mut [SpellEffect]) {
    for effect in effects {
        if effect.kind == E_TRIGGER && effect.target == T_SELF && effect.period_ms > 0 {
            effect.kind = A_PERIODIC_SELF_TRIGGER;
        }
    }
}

pub(super) fn activate(ctx: &ReducerContext, unit: &WorldEntity, template: &CreatureTemplate) {
    if super::battle_standards::on_spawn(ctx, unit, template.totem_spell_id) {
        return;
    }
    if crate::encounter::dungeons::zulfarrak::ward(ctx, unit) {
        return;
    }
    let summoned = super::eventai::mobility::totem_slot(ctx, unit.guid).is_some();
    if !summoned && template.traits & creature_traits::TOTEM_AI == 0 {
        return;
    }
    let spell_id = template.totem_spell_id;
    let Ok(mut spell) = LoadedSpell::load(ctx, spell_id) else {
        return;
    };
    if spell.header.cast_time_ms != 0 {
        ctx.db.game_active_totem().insert(ActiveTotem {
            creature_guid: unit.guid,
            spell_id,
            victim: 0,
        });
        return;
    }
    prepare_pulses(&mut spell.effects);
    // Ordinary creatures running TotemAI only cast a passive spell that applies an Aura.
    if summoned || spell.effects.iter().any(|e| e.kind & KIND_AURA_BIT != 0) {
        if let Err(error) = spell.cast_triggered(ctx, unit.guid, unit.level as u8, unit.guid) {
            spacetimedb::log::warn!("totem {} failed to cast {spell_id}: {error}", unit.guid);
        }
    }
}

pub(super) fn update(ctx: &ReducerContext, scope: &TickScope) {
    let active = ctx.db.game_active_totem();
    let entities = ctx.db.game_world_entity();
    let slice = scope.slice();
    let due: Vec<_> = active
        .iter()
        .filter(|ai| slice.owns(ai.creature_guid))
        .collect();
    for mut ai in due {
        let Some(mut unit) = entities.guid().find(ai.creature_guid) else {
            forget(ctx, ai.creature_guid);
            continue;
        };
        if !scope.covers(unit.instance_id)
            || unit.dead
            || crate::spell::is_non_melee_spell_casting(ctx, unit.guid)
        {
            continue;
        }
        let owner = (unit.owner_guid != 0)
            .then(|| entities.guid().find(unit.owner_guid))
            .flatten();
        if unit.owner_guid != 0
            && owner.as_ref().is_none_or(|o| {
                (o.is_player() && o.dead)
                    || unit.map_id != o.map_id
                    || unit.instance_id != o.instance_id
                    || crate::world::distance_sq(ctx, &unit, o)
                        > lyracore_shared::spatial::DEFAULT_VISIBILITY_RADIUS.powi(2)
            })
        {
            continue;
        }
        let Ok(spell) = LoadedSpell::load(ctx, ai.spell_id) else {
            continue;
        };
        let target = victim(
            ctx,
            &unit,
            owner.as_ref(),
            ai.victim,
            spell.header.range_yd as f32,
        );
        let guid = target.as_ref().map_or(0, |t| t.guid);
        if ai.victim != guid {
            ai.victim = guid;
            active.creature_guid().update(ai);
        }
        let Some(target) = target else { continue };
        let at = crate::world::position(ctx, &target);
        super::leg::stop_facing(ctx, &mut unit, (at.x, at.y));
        let request = CastRequest::new(unit.guid, spell.header.spell_id, unit.level as u8, guid);
        unit.update(ctx);
        // The usual cast gates and pending cast own cooldown, line of sight and completion.
        let _ = crate::spell::begin_loaded_cast(
            ctx,
            &request,
            &spell,
            CreatureSpellCasterAdmission::Living,
        );
    }
}

fn victim(
    ctx: &ReducerContext,
    unit: &WorldEntity,
    owner: Option<&WorldEntity>,
    previous: u64,
    range: f32,
) -> Option<WorldEntity> {
    let entities = ctx.db.game_world_entity();
    let valid = |target: &WorldEntity| {
        target.guid != unit.guid
            && target.guid != unit.owner_guid
            && (unit.owner_guid == 0 || target.owner_guid != unit.owner_guid)
            && !target.dead
            && !target.godmode
            && unit.map_id == target.map_id
            && unit.instance_id == target.instance_id
            && crate::world::distance_sq(ctx, unit, target) <= range * range
            && crate::combat::flags_allow_harm(ctx, unit, target)
            && crate::combat::may_harm(ctx, unit, target)
            && !super::eventai::movement::returning_home(ctx, target.guid)
            && !crate::spell::is_stealthed(ctx, target.guid)
            && !crate::npc_interaction::invisible_to_living(ctx, target)
    };
    let preferred = entities.guid().find(previous).or_else(|| {
        let owner = owner?;
        let attacks = ctx.db.game_melee_attack();
        let guid = attacks
            .attacker_guid()
            .find(owner.guid)
            .map(|a| a.target_guid)
            .or_else(|| {
                attacks
                    .by_target()
                    .filter(owner.guid)
                    .map(|a| a.attacker_guid)
                    .min()
            })?;
        entities.guid().find(guid)
    });
    if let Some(target) = preferred.filter(valid) {
        return Some(target);
    }
    let at = crate::world::position(ctx, unit);
    let by = owner.and_then(|o| crate::pvp::affecting_character(ctx, o));
    crate::helpers::entities_near(ctx, unit.map_id, unit.instance_id, at.x, at.y, range)
        .into_iter()
        .filter(valid)
        .filter(|target| crate::combat::is_hostile_target(ctx, unit, target))
        .filter(|target| {
            // NearestAttackableUnitInObjectRangeCheck cannot opt the owner into PvP.
            by.zip(crate::pvp::affecting_character(ctx, target))
                .is_none_or(|(by, of)| {
                    by.flagged
                        || by.both_ffa(of)
                        || crate::duel::active_opponents(ctx, by.guid, of.guid)
                })
        })
        .min_by(|a, b| {
            crate::world::distance_sq(ctx, unit, a)
                .total_cmp(&crate::world::distance_sq(ctx, unit, b))
                .then_with(|| a.guid.cmp(&b.guid))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn magma_pulses_on_its_amplitude_but_instant_triggers_stay_instant() {
        let mut effects = [SpellEffect::blank(8188, 0), SpellEffect::blank(8188, 1)];
        for effect in &mut effects {
            effect.kind = E_TRIGGER;
            effect.target = T_SELF;
            effect.trigger_spell = 8187;
        }
        effects[0].period_ms = 2000;
        prepare_pulses(&mut effects);
        assert_eq!(effects[0].kind, A_PERIODIC_SELF_TRIGGER);
        assert_eq!(effects[0].trigger_spell, 8187);
        assert_eq!(effects[0].period_ms, 2000);
        assert_eq!(effects[1].kind, E_TRIGGER);
    }
}
