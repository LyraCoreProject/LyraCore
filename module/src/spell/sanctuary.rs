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
    interrupt_nearby_casts(ctx, unit, kill_delayed, |other| {
        crate::combat::relation(ctx, unit, other) != crate::combat::Relation::Friendly
    });
}

/// HandleModStealth interrupts incoming casts but preserves missiles in flight.
/// A Hunter's Mark exempts only the caster who can still track the unit.
pub(super) fn stealth_entered(ctx: &ReducerContext, unit: &WorldEntity) {
    let marks: Vec<_> = super::auras_on(ctx, unit.guid)
        .filter(|a| {
            super::control::source_aura(a.eff_kind, a.eff_p1) == Some(super::control::MOD_STALKED)
        })
        .map(|a| a.caster_guid)
        .collect();
    interrupt_nearby_casts(ctx, unit, false, |other| {
        !marks.contains(&other.guid)
            && crate::combat::relation(ctx, unit, other) != crate::combat::Relation::Friendly
    });
}

/// Death, spirit release and revival interrupt friendly casts too, but leave missiles in flight.
pub(crate) fn interrupt_casts_on_life_change(ctx: &ReducerContext, unit: &WorldEntity) {
    let radius = crate::combat::reach::bounding_radius(ctx, unit);
    interrupt_nearby_casts(ctx, unit, false, |other| {
        let range = CAST_ON_ME_RANGE + radius + crate::combat::reach::bounding_radius(ctx, other);
        !other.dead && crate::world::distance_sq(ctx, unit, other) < range * range
    });
}

fn interrupt_nearby_casts(
    ctx: &ReducerContext,
    unit: &WorldEntity,
    kill_delayed: bool,
    eligible: impl Fn(&WorldEntity) -> bool,
) {
    let at = crate::world::position(ctx, unit);
    let mut nearby = crate::helpers::entities_near(
        ctx,
        unit.map_id,
        unit.instance_id,
        at.x,
        at.y,
        CAST_ON_ME_RANGE,
    );
    nearby.sort_unstable_by_key(|other| other.guid);
    for other in nearby {
        if other.guid == unit.guid || !eligible(&other) {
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

fn contested_guard(flags: u32) -> bool {
    flags & 0x1000 != 0
}

fn guards_on(ctx: &ReducerContext, target: u64) -> Vec<u64> {
    use crate::{game_faction_template, game_threat};
    let mut enemies: Vec<_> = ctx
        .db
        .game_threat()
        .by_source()
        .filter(target)
        .map(|r| r.creature_guid)
        .chain(
            ctx.db
                .game_melee_attack()
                .by_target()
                .filter(target)
                .map(|r| r.attacker_guid),
        )
        .collect();
    enemies.sort_unstable();
    enemies.dedup();
    enemies.retain(|guid| {
        ctx.db
            .game_world_entity()
            .guid()
            .find(*guid)
            .filter(|u| !u.is_player())
            .and_then(|u| ctx.db.game_faction_template().id().find(u.faction_template))
            .is_some_and(|template| contested_guard(template.flags))
    });
    enemies
}

impl WorldEntity {
    pub(crate) fn detectable_at(&self, now_ms: u64) -> bool {
        self.undetectable_until_ms <= now_ms
    }
}

/// Unit::InterruptAttacksOnMe spares contested guards under the 1.12 Vanish rule.
fn interrupt_attacks_on(ctx: &ReducerContext, unit: &WorldEntity, guards: &[u64]) {
    let attackers: Vec<u64> = ctx
        .db
        .game_melee_attack()
        .by_target()
        .filter(&unit.guid)
        .map(|attack| attack.attacker_guid)
        .filter(|guid| !guards.contains(guid))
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
/// target's combat except for contested guards. Another sanctuary empties a creature's own threat.
pub(crate) fn apply(ctx: &ReducerContext, spell: &Spell, target_guid: u64) {
    let Some(unit) = ctx.db.game_world_entity().guid().find(target_guid) else {
        return;
    };
    interrupt_casts_on(ctx, &unit, true);
    if is_vanish(spell) {
        let guards = guards_on(ctx, target_guid);
        interrupt_attacks_on(ctx, &unit, &guards);
        crate::combat::engage::vanish(ctx, target_guid, &guards);
        if guards.is_empty() && unit.is_player() {
            if let Some(mut rogue) = ctx.db.game_world_entity().guid().find(target_guid) {
                rogue.undetectable_until_ms = crate::time::now_ms(ctx) + 1000;
                rogue.update(ctx);
            }
        }
        return;
    }
    interrupt_attacks_on(ctx, &unit, &[]);
    if !unit.is_player() {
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
    fn vanish_spares_contested_guards_and_detection_returns_at_one_second() {
        assert!(contested_guard(0x1001));
        assert!(!contested_guard(0x0401));
        let mut rogue = WorldEntity::blank(1, 0, 0, [0.0; 4]);
        rogue.undetectable_until_ms = 12_000;
        assert!(!rogue.detectable_at(11_999));
        assert!(rogue.detectable_at(12_000));
    }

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
