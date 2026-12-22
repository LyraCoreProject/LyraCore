//! vmangos d9173eca boss_arcanist_doan.cpp, Reset, Aggro and UpdateAI.
use super::{ahnqiraj::cast, TickScope};
use crate::{
    encounter::dungeons::dialogue,
    game_melee_attack, game_world_entity,
    spell::{self, CreatureSpellStartMode::Direct},
    threat, time, WorldEntity,
};
use spacetimedb::{
    rand::{seq::SliceRandom, Rng},
    table, ReducerContext, SpacetimeType, Table,
};

const MAP: u32 = 189;
const BOSS: u32 = 6487;
const BUBBLE: u32 = 9438;
const DETONATION: u32 = 9435;
const POLYMORPH: u32 = 13323;
const SILENCE: u32 = 8988;
const EXPLOSION: u32 = 9433;

#[derive(SpacetimeType, Clone, Copy, Debug, PartialEq, Eq)]
pub enum DoanBubble {
    Ready,
    DetonateNext,
    Spent,
}

#[table(
    accessor = game_doan,
    name = "volatile_game_doan",
    index(accessor = by_instance, btree(columns = [instance_id])),
)]
pub struct Doan {
    #[primary_key]
    pub creature_guid: u64,
    pub instance_id: u64,
    pub last_ms: u64,
    pub bubble: DoanBubble,
    pub polymorph_ms: u64,
    pub silence_ms: u64,
    pub explosion_ms: u64,
}
crate::outside_table_catalog!(game_doan);

impl Doan {
    fn new(creature_guid: u64, instance_id: u64, last_ms: u64) -> Self {
        Self {
            creature_guid,
            instance_id,
            last_ms,
            bubble: DoanBubble::Ready,
            polymorph_ms: 20000,
            silence_ms: 15000,
            explosion_ms: 3000,
        }
    }

    fn fight(
        &mut self,
        diff: u64,
        health: (u32, u32),
        shielded: bool,
        casting: bool,
        mut attempt: impl FnMut(u32),
        silence_delay: impl FnOnce() -> u64,
    ) {
        // The pending attempt precedes HasAura, even if Bubble failed or was removed.
        if self.bubble == DoanBubble::DetonateNext {
            self.bubble = DoanBubble::Spent;
            attempt(DETONATION);
        }
        if shielded {
            return;
        }
        if self.bubble == DoanBubble::Ready && health.0 <= health.1 / 2 {
            if casting {
                return;
            }
            attempt(BUBBLE);
            self.bubble = DoanBubble::DetonateNext;
            // UpdateAI still advances the rotation on the tick that starts Bubble.
        }
        if self.polymorph_ms < diff {
            attempt(POLYMORPH);
            self.polymorph_ms = 20000;
        } else {
            self.polymorph_ms -= diff;
        }
        if self.silence_ms < diff {
            attempt(SILENCE);
            self.silence_ms = silence_delay();
        } else {
            self.silence_ms -= diff;
        }
        if self.explosion_ms < diff {
            attempt(EXPLOSION);
            self.explosion_ms = 8000;
        } else {
            self.explosion_ms -= diff;
        }
    }
}

fn boss(unit: &WorldEntity) -> bool {
    unit.entry == BOSS && unit.map_id == MAP && unit.instance_id != 0 && !unit.is_player()
}

pub(crate) fn holds_attacks(ctx: &ReducerContext, unit: &WorldEntity) -> bool {
    boss(unit) && spell::has_aura(ctx, unit.guid, BUBBLE)
}

pub(super) fn aggro(ctx: &ReducerContext, unit: &WorldEntity) {
    if boss(unit) && !unit.dead {
        let rows = ctx.db.game_doan();
        if rows.creature_guid().find(unit.guid).is_none() {
            rows.insert(Doan::new(unit.guid, unit.instance_id, time::now_ms(ctx)));
            dialogue::say_by_guid(ctx, unit.guid, 6199);
        }
    }
}

pub(super) fn forget(ctx: &ReducerContext, guid: u64) {
    ctx.db.game_doan().creature_guid().delete(guid);
}

pub(super) fn reset(ctx: &ReducerContext, unit: &WorldEntity) {
    if boss(unit) {
        forget(ctx, unit.guid);
        if !unit.dead {
            spell::strip_spell_auras(ctx, unit.guid, &[BUBBLE]);
        }
    }
}

pub(super) fn died(ctx: &ReducerContext, death: &crate::hooks::CreatureDeathPayload) {
    if death.entry == BOSS {
        forget(ctx, death.creature_guid);
    }
}

fn attack(ctx: &ReducerContext, unit: &WorldEntity, victim: u64, id: u32) {
    let target = match id {
        DETONATION => {
            dialogue::say_by_guid(ctx, unit.guid, 6200);
            unit.guid
        }
        BUBBLE => unit.guid,
        POLYMORPH => {
            let ranked = threat::ranked(ctx, unit.guid);
            let Some(&(target, _)) = ranked.get(1..).and_then(|rest| rest.choose(&mut ctx.rng()))
            else {
                return;
            };
            target
        }
        _ => victim,
    };
    cast(ctx, unit, id, target, Direct);
}

pub(super) fn update(ctx: &ReducerContext, scope: &TickScope) {
    let now = time::now_ms(ctx);
    let rows = ctx.db.game_doan();
    let units = ctx.db.game_world_entity();
    let active: Vec<_> = match scope {
        TickScope::Only(instance) => rows.by_instance().filter(*instance).collect(),
        TickScope::CatchAll { .. } => rows
            .by_instance()
            .filter(1u64..)
            .filter(|r| scope.owns(r.creature_guid, r.instance_id))
            .collect(),
    };
    for mut row in active {
        let guid = row.creature_guid;
        let Some(unit) = units
            .guid()
            .find(guid)
            .filter(|u| boss(u) && !u.dead && u.instance_id == row.instance_id)
        else {
            forget(ctx, guid);
            continue;
        };
        let previous = row.last_ms;
        row.last_ms = now;
        if let Some(victim) = ctx
            .db
            .game_melee_attack()
            .attacker_guid()
            .find(guid)
            .and_then(|a| units.guid().find(a.target_guid))
            .filter(|u| !u.dead && u.map_id == MAP && u.instance_id == row.instance_id)
        {
            row.fight(
                now.saturating_sub(previous),
                (unit.health, unit.max_health),
                holds_attacks(ctx, &unit),
                spell::is_non_melee_spell_casting(ctx, guid),
                |id| attack(ctx, &unit, victim.guid, id),
                || ctx.rng().gen_range(15000..=20000),
            );
        }
        // A spell callback can end the encounter.
        if rows
            .creature_guid()
            .find(guid)
            .is_some_and(|r| r.last_ms == previous)
        {
            rows.creature_guid().update(row);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tick(row: &mut Doan, diff: u64, hp: u32, shielded: bool, casting: bool) -> Vec<u32> {
        let mut casts = Vec::new();
        row.fight(
            diff,
            (hp, 100),
            shielded,
            casting,
            |id| casts.push(id),
            || 17500,
        );
        casts
    }

    #[test]
    fn bubble_waits_for_an_idle_cast_at_half_then_detonates_once_before_the_aura_gate() {
        let mut row = Doan::new(1, 2, 0);
        assert!(tick(&mut row, 2000, 51, false, false).is_empty());
        assert!(tick(&mut row, 4000, 50, false, true).is_empty());
        assert_eq!(tick(&mut row, 1000, 50, false, false), [BUBBLE]);
        assert_eq!(tick(&mut row, 500, 60, true, false), [DETONATION]);
        assert!(tick(&mut row, 22000, 40, true, false).is_empty());
        assert_eq!(
            (row.polymorph_ms, row.silence_ms, row.explosion_ms),
            (17000, 12000, 0)
        );
        assert_eq!(tick(&mut row, 1, 40, false, false), [EXPLOSION]);
    }

    #[test]
    fn a_missing_bubble_aura_does_not_cancel_or_repeat_detonation() {
        let mut row = Doan::new(1, 2, 0);
        assert_eq!(tick(&mut row, 3001, 49, false, false), [BUBBLE, EXPLOSION]);
        assert_eq!(
            tick(&mut row, 8001, 49, false, false),
            [DETONATION, EXPLOSION]
        );
        assert!(tick(&mut row, 1, 49, false, false).is_empty());
    }

    #[test]
    fn rotation_spends_strict_timers_in_order_even_when_casts_are_refused() {
        let mut row = Doan::new(1, 2, 0);
        assert_eq!(
            tick(&mut row, 20000, 100, false, true),
            [SILENCE, EXPLOSION]
        );
        assert_eq!(tick(&mut row, 1, 100, false, true), [POLYMORPH]);
        assert_eq!(
            (row.polymorph_ms, row.silence_ms, row.explosion_ms),
            (20000, 17499, 7999)
        );
        assert_eq!(
            tick(&mut row, 20001, 100, false, false),
            [POLYMORPH, SILENCE, EXPLOSION]
        );
    }
}
