//! Zul'Gurub, boss_renataki.cpp and ScriptedAI::{EnterVanish, LeaveVanish, Ambush}.
use super::{ahnqiraj::cast, cycle, leg, TickScope};
use crate::{
    aoi, combat, game_melee_attack, game_pending_spell_impact, game_world_entity, helpers,
    spell::{self, CreatureSpellStartMode::Triggered},
    threat, time,
    world::{self, Position},
    WorldEntity,
};
use lyracore_shared::constants::unit_flags::{NOT_SELECTABLE, SPAWNING};
use spacetimedb::{rand::Rng, table, ReducerContext, Table};

const BOSS: u32 = 15084;
const MAP: u32 = 309;
const AMBUSH: u32 = 24337;
const VANISH: u32 = NOT_SELECTABLE | SPAWNING;

#[table(
    accessor = game_renataki,
    name = "volatile_game_renataki",
    index(accessor = by_due, btree(columns = [due_ms])),
)]
pub struct Renataki {
    #[primary_key]
    pub creature_guid: u64,
    pub instance_id: u64,
    pub due_ms: u64,
    pub vanished: bool,
}
crate::outside_table_catalog!(game_renataki);

impl Renataki {
    fn advance(&mut self, now: u64, repeat: impl FnOnce() -> u64) {
        self.vanished = !self.vanished;
        // UpdateAI returns throughout the hidden phase, including the ambush tick.
        self.due_ms = now + if self.vanished { 20000 } else { repeat() };
    }
}

fn boss(unit: &WorldEntity) -> bool {
    unit.entry == BOSS && unit.map_id == MAP && unit.instance_id != 0
}

pub(crate) fn hidden(unit: &WorldEntity) -> bool {
    boss(unit) && unit.unit_flags & VANISH == VANISH
}

pub(super) fn aggro(ctx: &ReducerContext, unit: &WorldEntity) {
    if !boss(unit) || unit.dead {
        return;
    }
    let rows = ctx.db.game_renataki();
    if rows.creature_guid().find(unit.guid).is_none() {
        rows.insert(Renataki {
            creature_guid: unit.guid,
            instance_id: unit.instance_id,
            due_ms: time::now_ms(ctx) + ctx.rng().gen_range(28000..=32000u64),
            vanished: false,
        });
    }
}

pub(super) fn forget(ctx: &ReducerContext, guid: u64) {
    ctx.db.game_renataki().creature_guid().delete(guid);
}

pub(super) fn reset(ctx: &ReducerContext, unit: &WorldEntity) {
    if boss(unit) {
        forget(ctx, unit.guid);
        if hidden(unit) {
            reveal(ctx, unit.guid);
        }
    }
}

pub(super) fn died(ctx: &ReducerContext, death: &crate::hooks::CreatureDeathPayload) {
    if death.entry == BOSS {
        forget(ctx, death.creature_guid);
        reveal(ctx, death.creature_guid);
    }
}

fn reveal(ctx: &ReducerContext, guid: u64) {
    if let Some(mut unit) = ctx.db.game_world_entity().guid().find(guid).filter(hidden) {
        unit.unit_flags &= !VANISH;
        unit.update(ctx);
        aoi::refresh_entity(ctx, guid);
    }
}

fn interrupt_incoming(ctx: &ReducerContext, boss: &WorldEntity) {
    use combat::engage::{relation, Relation};
    let at = world::position(ctx, boss);
    let impacts = ctx.db.game_pending_spell_impact();
    for caster in helpers::entities_near(ctx, MAP, boss.instance_id, at.x, at.y, 100.) {
        if world::position(ctx, &caster).dist_sq(&at) > 100. * 100.
            || matches!(
                relation(ctx, boss, &caster),
                Relation::Friendly | Relation::SelfUnit
            )
        {
            continue;
        }
        if spell::pending_cast(ctx, caster.guid).is_some_and(|c| c.target_guid == boss.guid) {
            spell::interrupt_cast(ctx, caster.guid);
        }
        if spell::channel_auras(ctx, caster.guid).any(|a| a.target_guid == boss.guid) {
            spell::break_channel(ctx, caster.guid);
        }
        for impact in impacts
            .by_caster()
            .filter(caster.guid)
            .filter(|i| i.target_guid == boss.guid)
        {
            impacts.scheduled_id().delete(impact.scheduled_id);
        }
    }
}

fn vanish(ctx: &ReducerContext, mut unit: WorldEntity) {
    let guid = unit.guid;
    leg::stop(ctx, &mut unit);
    unit.leg_ends_ms = 0;
    unit.unit_flags |= VANISH;
    unit.target_guid = 0;
    let unit = unit.update(ctx);
    aoi::refresh_entity(ctx, guid);
    interrupt_incoming(ctx, &unit);
    let attackers: Vec<_> = ctx
        .db
        .game_melee_attack()
        .by_target()
        .filter(guid)
        .map(|a| a.attacker_guid)
        .collect();
    for attacker in attackers {
        combat::stop_attack_for(ctx, attacker);
        combat::engage::clear_target(ctx, attacker);
    }
    combat::stop_attack_for(ctx, guid);
    // Keep the hostile references. They are the pool for the later random roll.
    threat::scale_all_threat(
        ctx,
        threat::ScaleAllThreat {
            creature_guid: guid,
            percent: -100,
        },
    );
}

fn behind(target: Position) -> Position {
    let (sin, cos) = target.orientation.sin_cos();
    Position {
        x: target.x - 4. * cos,
        y: target.y - 4. * sin,
        ..target
    }
}

fn ambush(ctx: &ReducerContext, mut unit: WorldEntity, target: &WorldEntity) {
    let at = behind(world::position(ctx, target));
    unit.place(at.x, at.y, at.z, world::MoveClock::Unchanged)
        .unexplored();
    unit.turn(at.orientation);
    unit.leg_ends_ms = 0;
    unit.unit_flags &= !VANISH;
    let unit = unit.update(ctx);
    leg::park_facing(ctx, &unit, at.orientation);
    aoi::refresh_entity(ctx, unit.guid);
    cast(ctx, &unit, AMBUSH, target.guid, Triggered);
    if ctx
        .db
        .game_world_entity()
        .guid()
        .find(target.guid)
        .is_some_and(|u| !u.dead)
    {
        cycle::direct_attack(ctx, unit.guid, target.guid);
    }
}

pub(super) fn update(ctx: &ReducerContext, scope: &TickScope) {
    let now = time::now_ms(ctx);
    let rows = ctx.db.game_renataki();
    let due: Vec<_> = rows
        .by_due()
        .filter(..now)
        .filter(|r| scope.owns(r.creature_guid, r.instance_id))
        .collect();
    for mut row in due {
        let guid = row.creature_guid;
        let units = ctx.db.game_world_entity();
        let Some(unit) = units
            .guid()
            .find(guid)
            .filter(|u| boss(u) && !u.dead && u.instance_id == row.instance_id)
        else {
            forget(ctx, guid);
            continue;
        };
        if !row.vanished
            && ctx
                .db
                .game_melee_attack()
                .attacker_guid()
                .find(guid)
                .is_none()
        {
            continue;
        }
        row.advance(now, || ctx.rng().gen_range(30000..=42000));
        let vanished = row.vanished;
        rows.creature_guid().update(row);
        if vanished {
            vanish(ctx, unit);
            continue;
        }
        let mut candidates: Vec<_> = threat::ranked(ctx, guid)
            .into_iter()
            .filter_map(|(source, _)| units.guid().find(source))
            .filter(|u| !combat::is_totem(ctx, u))
            .collect();
        if candidates.is_empty() {
            reset(ctx, &unit);
            combat::swing::evade(ctx, guid);
            continue;
        }
        let target = candidates.swap_remove(ctx.rng().gen_range(0..candidates.len()));
        ambush(ctx, unit, &target);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeat_clock_runs_only_while_visible() {
        let mut row = Renataki {
            creature_guid: 1,
            instance_id: 2,
            due_ms: 28000,
            vanished: false,
        };
        row.advance(28001, || panic!());
        assert!(row.vanished);
        assert_eq!(row.due_ms, 48001);
        row.advance(48075, || 42000);
        assert!(!row.vanished);
        assert_eq!(row.due_ms, 90075);
        row.advance(90076, || panic!());
        assert_eq!(row.due_ms, 110076);
    }

    #[test]
    fn ambush_lands_four_yards_behind_the_attackers_current_heading() {
        let target = Position {
            x: 7.,
            y: 10.,
            z: 3.,
            orientation: std::f32::consts::FRAC_PI_2,
        };
        let at = behind(target);
        assert!((at.x - 7.).abs() < 0.00001);
        assert_eq!((at.y, at.z, at.orientation), (6., 3., target.orientation));
    }

    #[test]
    fn concealment_is_specific_to_the_instanced_boss_and_both_flags() {
        let mut unit = WorldEntity::blank(1, MAP, 2, [0.; 4]);
        unit.entry = BOSS;
        unit.unit_flags = NOT_SELECTABLE;
        assert!(!hidden(&unit));
        unit.unit_flags |= SPAWNING;
        assert!(hidden(&unit));
        unit.instance_id = 0;
        assert!(!hidden(&unit));
    }
}
