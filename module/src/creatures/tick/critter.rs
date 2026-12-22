//! vmangos CritterAI. A second hit refreshes combat, but the running movement
//! generator keeps both its original source and its original deadline.
use lyracore_shared::spell::taxonomy::{
    E_DAMAGE, E_FINISHER_DAMAGE, E_NEXT_SWING, E_POWER_BURN, E_WEAPON_STRIKE,
};
use spacetimedb::{table, ReducerContext, Table};

use crate::creatures::eventai::mobility::ordinary_critter;
use crate::{game_world_entity, SpellEffect};

const ESCAPE_MS: u64 = 30_000;

#[table(
    accessor = game_critter_escape,
    name = "volatile_game_critter_escape",
    index(accessor = by_evade, btree(columns = [evade_at_ms])),
    index(accessor = by_flight, btree(columns = [flee_until_ms]))
)]
#[derive(Default)]
pub struct CritterEscape {
    #[primary_key]
    pub creature_guid: u64,
    pub source: u64,
    pub flee_until_ms: u64,
    // An idle critter keeps its remaining combat time until combat resumes.
    pub evade_at_ms: u64,
    pub remaining_ms: u64,
    pub rout_resume_ms: u64,
}

crate::outside_table_catalog!(game_critter_escape);

impl CritterEscape {
    fn resume(&mut self, now: u64) {
        self.evade_at_ms = (now + self.remaining_ms).max(1);
    }

    fn pause(&mut self, now: u64) {
        self.remaining_ms = self.evade_at_ms.saturating_sub(now);
        self.evade_at_ms = 0;
    }

    fn hit(&mut self, now: u64, source: Option<u64>) -> bool {
        self.evade_at_ms = now + ESCAPE_MS;
        let Some(source) = source.filter(|_| now >= self.flee_until_ms) else {
            return false;
        };
        self.source = source;
        self.rout_resume_ms = 0;
        self.flee_until_ms = self.evade_at_ms;
        true
    }
}

pub(crate) fn enter_combat(ctx: &ReducerContext, guid: u64) {
    if !ordinary_critter(ctx, guid) {
        return;
    }
    let escapes = ctx.db.game_critter_escape();
    let now = crate::time::now_ms(ctx);
    if let Some(mut row) = escapes.creature_guid().find(guid) {
        row.resume(now);
        escapes.creature_guid().update(row);
    } else {
        // CritterAI starts with a zero timer. A landed hit arms it before UpdateAI.
        escapes.insert(CritterEscape {
            creature_guid: guid,
            evade_at_ms: now.max(1),
            ..Default::default()
        });
    }
}

pub(crate) fn leave_combat(ctx: &ReducerContext, guid: u64) {
    let escapes = ctx.db.game_critter_escape();
    if let Some(mut row) = escapes
        .creature_guid()
        .find(guid)
        .filter(|row| row.evade_at_ms != 0)
    {
        row.pause(crate::time::now_ms(ctx));
        escapes.creature_guid().update(row);
    }
}

fn triggers_escape(harmful: bool, effects: &[SpellEffect]) -> bool {
    harmful
        && !effects.iter().any(|effect| {
            matches!(
                effect.kind,
                E_DAMAGE | E_FINISHER_DAMAGE | E_WEAPON_STRIKE | E_NEXT_SWING | E_POWER_BURN
            )
        })
}

pub(crate) fn spell_hit(
    ctx: &ReducerContext,
    caster: u64,
    target: u64,
    spell: &crate::Spell,
    effects: &[SpellEffect],
) {
    if triggers_escape(crate::spell::spell_is_harmful(spell, effects), effects) {
        hit(ctx, target, caster);
    }
}

pub(crate) fn hit(ctx: &ReducerContext, target: u64, source: u64) {
    if !ordinary_critter(ctx, target) {
        return;
    }
    let entities = ctx.db.game_world_entity();
    let Some(mut c) = entities.guid().find(target).filter(|c| !c.dead) else {
        return;
    };
    let escapes = ctx.db.game_critter_escape();
    let prior = escapes.creature_guid().find(target);
    let exists = prior.is_some();
    let mut escape = prior.unwrap_or(CritterEscape {
        creature_guid: target,
        ..Default::default()
    });
    let from = (entities.guid().find(source).is_some()
        && !crate::spell::prevents_fleeing(ctx, target))
    .then_some(source);
    let now = crate::time::now_ms(ctx);
    let in_combat = c.in_combat();
    if escape.hit(now, from) {
        crate::creatures::leg::stop(ctx, &mut c);
        c.leg_ends_ms = 0;
        c.update(ctx);
    }
    if !in_combat {
        escape.pause(now);
    }
    if exists {
        escapes.creature_guid().update(escape);
    } else {
        escapes.insert(escape);
    }
}

pub(super) fn cancel_flight(ctx: &ReducerContext, guid: u64) {
    let escapes = ctx.db.game_critter_escape();
    if let Some(mut escape) = escapes
        .creature_guid()
        .find(guid)
        .filter(|row| row.flee_until_ms > crate::time::now_ms(ctx))
    {
        if let Some(mut c) = ctx.db.game_world_entity().guid().find(guid) {
            crate::creatures::leg::stop(ctx, &mut c);
            c.update(ctx);
        }
        escape.flee_until_ms = 0;
        escapes.creature_guid().update(escape);
    }
}

pub(super) fn forget(ctx: &ReducerContext, guid: u64) {
    ctx.db.game_critter_escape().creature_guid().delete(guid);
}

pub(super) fn update(ctx: &ReducerContext, scope: &super::TickScope) {
    let now = crate::time::now_ms(ctx);
    let escapes = ctx.db.game_critter_escape();
    let mut due: Vec<_> = escapes
        .by_evade()
        .filter(1u64..=now)
        .filter(|row| scope.slice().owns(row.creature_guid))
        .map(|row| row.creature_guid)
        .collect();
    due.sort_unstable();
    for guid in due {
        let Some(c) = ctx.db.game_world_entity().guid().find(guid) else {
            forget(ctx, guid);
            continue;
        };
        if !scope.covers(c.instance_id) {
            continue;
        }
        if c.dead || !ordinary_critter(ctx, guid) {
            forget(ctx, guid);
            continue;
        }
        if let Some(mut row) = escapes
            .creature_guid()
            .find(guid)
            .filter(|row| row.evade_at_ms != 0 && row.evade_at_ms <= now)
        {
            row.evade_at_ms = 0;
            row.remaining_ms = ESCAPE_MS;
            row.flee_until_ms = 0;
            row.source = 0;
            escapes.creature_guid().update(row);
            if c.in_combat() {
                crate::combat::swing::evade_one(ctx, guid);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lyracore_shared::spell::taxonomy::A_PERIODIC_DAMAGE;

    #[test]
    fn only_combat_time_counts_toward_evade() {
        let mut escape = CritterEscape::default();
        escape.hit(1_000, Some(1));
        escape.pause(11_000);
        assert_eq!(escape.evade_at_ms, 0);
        escape.resume(60_000);
        assert_eq!(escape.evade_at_ms, 80_000);
        assert_eq!(escape.flee_until_ms, 31_000);
    }

    #[test]
    fn a_second_hit_refreshes_combat_without_restarting_or_redirecting_flight() {
        let mut escape = CritterEscape::default();
        let start = u64::from(u32::MAX) - 500;
        assert!(escape.hit(start, Some(1)));
        assert!(!escape.hit(start + 10_000, Some(2)));
        assert_eq!(escape.source, 1);
        assert_eq!(escape.flee_until_ms, start + 30_000);
        assert_eq!(escape.evade_at_ms, start + 40_000);
        assert!(escape.hit(start + 30_000, Some(2)));
        assert_eq!(escape.source, 2);
        assert_eq!(escape.flee_until_ms, start + 60_000);
        assert!(!escape.hit(start + 60_000, None));
        assert_eq!(escape.flee_until_ms, start + 60_000);
        assert_eq!(escape.evade_at_ms, start + 90_000);
    }

    #[test]
    fn only_harmful_spells_without_direct_damage_trigger_escape_on_landing() {
        let mut effects = [SpellEffect::blank(1, 0), SpellEffect::blank(1, 1)];
        effects[0].kind = A_PERIODIC_DAMAGE;
        assert!(!triggers_escape(false, &effects));
        assert!(triggers_escape(true, &effects));
        for kind in [
            E_DAMAGE,
            E_FINISHER_DAMAGE,
            E_WEAPON_STRIKE,
            E_NEXT_SWING,
            E_POWER_BURN,
        ] {
            effects[1].kind = kind;
            assert!(!triggers_escape(true, &effects));
        }
    }
}
