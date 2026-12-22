//! boss_jeklik.cpp (vMaNGOS d9173eca). Both summon timers run before the cast gate.
use super::{super::dialogue, living, MAP};
use crate::creatures::{
    eventai::mobility::{set_react_state, SummonDespawn},
    place_temporary_summon, CreatureReactState, SummonLocation,
};
use crate::spell::{self, CastRequest, CreatureSpellCasterAdmission};
use crate::{game_melee_attack, game_world_entity, threat, time, world, WorldEntity};
use spacetimedb::{rand::Rng, table, ReducerContext, Table};

pub(super) const BOSS: u32 = 14517;
pub(super) const RIDER: u32 = 14965;
pub(crate) const LIQUID_FIRE: u32 = 23970;

#[table(accessor = game_jeklik_timer, name = "volatile_game_jeklik_timer")]
pub struct JeklikTimer {
    #[primary_key]
    pub guid: u64,
    pub last_ms: u64,
    pub bats_ms: u64,
    pub riders_ms: u64,
    pub phase_two: bool,
    pub bomb_ms: u64,
}
crate::outside_table_catalog!(game_jeklik_timer);

impl JeklikTimer {
    fn new(guid: u64, last_ms: u64) -> Self {
        Self {
            guid,
            last_ms,
            bats_ms: 40000,
            riders_ms: 10000,
            phase_two: false,
            bomb_ms: 2000,
        }
    }

    fn summons(&mut self, diff: u64, health: u32, max: u32) -> (usize, bool) {
        let twice = u64::from(health) * 2;
        self.phase_two |= twice < u64::from(max);
        // Healing can resume the first timer without ending phase two.
        let bats = twice > u64::from(max) && elapsed(&mut self.bats_ms, diff, 65000);
        let rider = self.phase_two && elapsed(&mut self.riders_ms, diff, 10000);
        (if bats { 6 } else { 0 }, rider)
    }

    fn throw(&mut self, diff: u64, repeat: impl FnOnce() -> u64) -> bool {
        self.bomb_ms = self.bomb_ms.saturating_sub(diff);
        if self.bomb_ms != 0 {
            return false;
        }
        self.bomb_ms = repeat();
        true
    }
}

fn elapsed(timer: &mut u64, diff: u64, repeat: u64) -> bool {
    if *timer < diff {
        *timer = repeat;
        true
    } else {
        *timer -= diff;
        false
    }
}

pub(crate) fn forget(ctx: &ReducerContext, guid: u64) {
    ctx.db.game_jeklik_timer().guid().delete(guid);
}

pub(super) fn combat(ctx: &ReducerContext, unit: &WorldEntity, engaged: bool) {
    forget(ctx, unit.guid);
    if engaged {
        ctx.db
            .game_jeklik_timer()
            .insert(JeklikTimer::new(unit.guid, time::now_ms(ctx)));
    }
}

pub(super) fn created(ctx: &ReducerContext, rider: &WorldEntity) {
    let _ = set_react_state(ctx, rider.guid, CreatureReactState::Passive);
    combat(ctx, rider, true);
}

fn attacker(ctx: &ReducerContext, ranked: &[(u64, i64)]) -> Option<u64> {
    (!ranked.is_empty()).then(|| ranked[ctx.rng().gen_range(0..ranked.len())].0)
}

fn summon(ctx: &ReducerContext, boss: &WorldEntity, bats: usize, rider: bool) {
    let ranked = threat::ranked(ctx, boss.guid);
    if bats > 0 {
        dialogue::say_by_guid(ctx, boss.guid, 10370);
    }
    for _ in 0..bats {
        let location = SummonLocation {
            x: -12294.0 + ctx.rng().gen_range(0.0..=5.0),
            y: -1382.0 + ctx.rng().gen_range(0.0..=5.0),
            z: 144.8304,
            orientation: 5.483,
            lifetime_ms: 15000,
            despawn: SummonDespawn::TimedOutOfCombat,
        };
        match place_temporary_summon(ctx, boss, 11368, location) {
            Ok(guid) => {
                if let Some(target) = attacker(ctx, &ranked) {
                    crate::combat::arm_creature_engagement(ctx, guid, target, true);
                }
            }
            Err(error) => spacetimedb::log::warn!("Jeklik bat: {error}"),
        }
    }
    if !rider {
        return;
    }
    let Some(target) =
        attacker(ctx, &ranked).and_then(|guid| ctx.db.game_world_entity().guid().find(guid))
    else {
        return;
    };
    let at = world::position(ctx, &target);
    let location = SummonLocation {
        x: at.x,
        y: at.y,
        z: at.z + 15.0,
        orientation: 0.0,
        lifetime_ms: 30 * 60 * 1000,
        despawn: SummonDespawn::TimedOutOfCombat,
    };
    match place_temporary_summon(ctx, boss, RIDER, location) {
        Ok(_) => dialogue::say_by_guid(ctx, boss.guid, 10369),
        Err(error) => spacetimedb::log::warn!("Jeklik rider: {error}"),
    }
}

pub(super) fn update(ctx: &ReducerContext, unit: &WorldEntity) {
    let timers = ctx.db.game_jeklik_timer();
    let Some(mut timer) = timers.guid().find(unit.guid) else {
        return;
    };
    let now = time::now_ms(ctx);
    let diff = now.saturating_sub(timer.last_ms);
    timer.last_ms = now;
    if unit.entry == BOSS {
        let victim = ctx
            .db
            .game_melee_attack()
            .attacker_guid()
            .find(unit.guid)
            .and_then(|attack| ctx.db.game_world_entity().guid().find(attack.target_guid));
        let (bats, rider) = if victim
            .is_some_and(|v| !v.dead && v.map_id == MAP && v.instance_id == unit.instance_id)
        {
            timer.summons(diff, unit.health, unit.max_health)
        } else {
            (0, false)
        };
        timers.guid().update(timer);
        if bats > 0 || rider {
            summon(ctx, unit, bats, rider);
        }
        return;
    }
    let Some(boss) = living(ctx, unit, BOSS).filter(|boss| timers.guid().find(boss.guid).is_some())
    else {
        crate::creatures::despawn_creature_entity(ctx, unit.guid);
        return;
    };
    let due = timer.throw(diff, || ctx.rng().gen_range(5000..=10000));
    timers.guid().update(timer);
    if due && world::distance_sq(ctx, unit, &boss) <= 150.0_f32.powi(2) {
        if let Some(target) = attacker(ctx, &threat::ranked(ctx, boss.guid)) {
            let request = CastRequest::new(unit.guid, LIQUID_FIRE, unit.level as u8, target);
            let _ = spell::begin_cast(ctx, &request, CreatureSpellCasterAdmission::Living);
        }
    }
}

fn bomb(guid: u64, level: u8, point: (f32, f32, f32)) -> CastRequest {
    let mut request = CastRequest::new(guid, 19629, level, guid);
    request.dest = Some(point);
    request
}

pub(crate) fn impact(ctx: &ReducerContext, rider: &WorldEntity, target: u64) {
    if rider.entry != RIDER || rider.map_id != MAP || rider.instance_id == 0 {
        return;
    }
    let Some(target) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(target)
        .filter(|t| t.map_id == MAP && t.instance_id == rider.instance_id)
    else {
        return;
    };
    let at = world::position(ctx, &target);
    let request = bomb(rider.guid, rider.level as u8, (at.x, at.y, at.z));
    let _ = spell::begin_cast(ctx, &request, CreatureSpellCasterAdmission::Living);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jeklik_pauses_six_bat_waves_at_half_health_and_keeps_riders_after_healing() {
        let mut timer = JeklikTimer::new(1, 0);
        assert_eq!(timer.summons(40000, 51, 100), (0, false));
        assert_eq!(timer.summons(10001, 50, 100), (0, false));
        assert_eq!(timer.summons(1, 51, 100), (6, false));
        assert_eq!(timer.summons(10000, 49, 100), (0, false));
        assert_eq!(timer.summons(1, 49, 100), (0, true));
        assert_eq!(timer.summons(65000, 51, 100), (0, true));
        assert_eq!(timer.summons(1, 51, 100), (6, false));
    }

    #[test]
    fn jeklik_rider_rearms_before_target_selection_and_bombs_the_impact_point() {
        let mut timer = JeklikTimer::new(7, 0);
        assert!(!timer.throw(1999, || unreachable!()));
        assert!(timer.throw(1, || 5000));
        assert!(!timer.throw(4999, || unreachable!()));
        assert!(timer.throw(1, || 10000));
        assert!(!timer.throw(9999, || unreachable!()));
        let request = bomb(7, 60, (1.0, 2.0, 3.0));
        assert_eq!((request.caster_guid, request.spell_id), (7, 19629));
        assert_eq!(request.dest, Some((1.0, 2.0, 3.0)));
    }
}
