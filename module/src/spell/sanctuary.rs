//! vmangos `Spell::EffectSanctuary` (Spell.dbc effect 79): Vanish, Divine Intervention and the
//! creature spells that shake off their attackers.
use lyracore_shared::spell::taxonomy::SPELL_FAMILY_ROGUE;
use spacetimedb::ReducerContext;

use crate::{
    game_melee_attack, game_pending_cast, game_pending_spell_impact, game_world_entity, Spell,
    WorldEntity,
};

// vmangos InterruptSpellsCastedOnMe searches this far for casters.
const CAST_ON_ME_RANGE: f32 = 100.0;
// SpellClassMask CF_ROGUE_VANISH.
const ROGUE_VANISH: u64 = 0x800;

/// vmangos `Unit::InterruptSpellsCastedOnMe(kill_delayed)`: each unit within 100 yards that is
/// not friendly to `unit` stops a cast in progress or a channel aimed at it. `kill_delayed` also
/// drops the missiles of the spells it aimed at the unit before they land.
pub(crate) fn interrupt_casts_on(ctx: &ReducerContext, unit: &WorldEntity, kill_delayed: bool) {
    let nearby = crate::helpers::entities_near(
        ctx,
        unit.map_id,
        unit.instance_id,
        unit.x,
        unit.y,
        CAST_ON_ME_RANGE,
    );
    for other in nearby {
        if other.guid == unit.guid
            || crate::combat::relation(ctx, unit, &other) == crate::combat::Relation::Friendly
        {
            continue;
        }
        let casting = ctx
            .db
            .game_pending_cast()
            .by_caster()
            .filter(&other.guid)
            .any(|cast| cast.target_guid == unit.guid);
        if casting {
            super::interrupt_cast(ctx, other.guid);
        }
        if super::channel_auras(ctx, other.guid)
            .any(|aura| aura.target_guid == unit.guid || aura.channel_target == unit.guid)
        {
            super::break_channel(ctx, other.guid);
        }
        if kill_delayed {
            let impacts = ctx.db.game_pending_spell_impact();
            let aimed: Vec<u64> = impacts
                .by_caster()
                .filter(&other.guid)
                .filter(|impact| impact.cast_target_guid == unit.guid)
                .map(|impact| impact.scheduled_id)
                .collect();
            for id in aimed {
                impacts.scheduled_id().delete(id);
            }
        }
    }
}

/// vmangos `Unit::InterruptAttacksOnMe`: every unit attacking `unit` stops its attack.
fn interrupt_attacks_on(ctx: &ReducerContext, unit: &WorldEntity) {
    let attackers: Vec<u64> = ctx
        .db
        .game_melee_attack()
        .by_target()
        .filter(&unit.guid)
        .map(|attack| attack.attacker_guid)
        .collect();
    let entities = ctx.db.game_world_entity();
    for attacker in attackers {
        crate::combat::stop_attack_for(ctx, attacker);
        let Some(mut attacker) = entities.guid().find(attacker) else {
            continue;
        };
        // Unit::AttackStop clears the victim; Player::SendAttackSwingCancelAttack tells its client.
        if attacker.is_player() {
            crate::native::combat::cancel_combat(ctx, attacker.guid);
        } else if attacker.target_guid != 0 {
            attacker.target_guid = 0;
            attacker.update(ctx);
        }
    }
}

pub(super) fn is_vanish(spell: &Spell) -> bool {
    spell.family_name == SPELL_FAMILY_ROGUE && spell.family_flags & ROGUE_VANISH != 0
}

/// The effect on its target: casts, missiles and attacks at it stop, and a Vanish also ends the
/// target's combat and every threat link to it. Another sanctuary empties a creature's own threat.
pub(crate) fn apply(ctx: &ReducerContext, spell: &Spell, target_guid: u64) {
    let Some(unit) = ctx.db.game_world_entity().guid().find(target_guid) else {
        return;
    };
    interrupt_casts_on(ctx, &unit, true);
    interrupt_attacks_on(ctx, &unit);
    if is_vanish(spell) {
        crate::combat::disengage(ctx, unit.guid);
    } else if !unit.is_player() {
        // Unit::DoResetThreat lowers each threat on the unit's own list to zero.
        crate::threat::scale_all_threat(
            ctx,
            crate::threat::ScaleAllThreat {
                creature_guid: unit.guid,
                percent: -100,
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_rogue_spell_with_the_vanish_family_flag_is_a_vanish() {
        let mut vanish = Spell::blank(1856, "Vanish");
        vanish.family_name = SPELL_FAMILY_ROGUE;
        vanish.family_flags = ROGUE_VANISH;
        assert!(is_vanish(&vanish));
        let mut intervention = Spell::blank(19752, "Divine Intervention");
        intervention.family_name = 10;
        intervention.family_flags = ROGUE_VANISH;
        assert!(!is_vanish(&intervention));
        assert!(!is_vanish(&Spell::blank(17624, "Petrification")));
    }
}
