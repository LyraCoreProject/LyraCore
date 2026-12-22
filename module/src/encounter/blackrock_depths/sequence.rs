//! Independent instance timers for Grimstone and the Grim Guzzler.
use super::*;
use spacetimedb::{reducer, table, ScheduleAt, SpacetimeType, Table, TimeDuration};

#[derive(SpacetimeType, Clone, Copy, PartialEq, Debug)]
pub enum DepthsStep {
    Beer(u32),
    Walk(u8),
    Arrived(u8),
    Keg,
    Door,
    React,
    Potion(u8),
    Guard,
    Patrol,
    Yell(u32),
    Arena(u8),
}

#[table(
    accessor = game_depths_timer,
    name = "volatile_game_depths_timer",
    scheduled(advance_depths),
)]
pub struct DepthsTimer {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
    #[index(btree)]
    pub instance: u64,
    pub step: DepthsStep,
}
crate::outside_table_catalog!(game_depths_timer);

pub(in crate::encounter) fn clear_sequences(ctx: &ReducerContext, instance: u64) {
    ctx.db.game_depths_timer().instance().delete(instance);
}

pub(super) fn later(ctx: &ReducerContext, instance: u64, ms: u32, step: DepthsStep) {
    let now = crate::time::now(ctx);
    let due = now
        .checked_add(TimeDuration::from_micros(i64::from(ms.max(1)) * 1000))
        .unwrap_or(now);
    ctx.db.game_depths_timer().insert(DepthsTimer {
        scheduled_id: 0,
        scheduled_at: crate::time::schedule_time(ctx, due),
        instance,
        step,
    });
}

pub(super) fn walk(
    ctx: &ReducerContext,
    unit: WorldEntity,
    to: (f32, f32, f32),
    run: bool,
    facing: Option<f32>,
) -> u32 {
    use crate::creatures::leg::{self, Course};
    let at = crate::world::position(ctx, &unit);
    let distance = (at.x - to.0).hypot(at.y - to.1).hypot(at.z - to.2);
    let ms = ((distance * 1000.0 / if run { 7.0 } else { 2.5 }) as u32).max(1);
    leg::start(
        ctx,
        unit,
        Course::straight(to, ms, run)
            .held_until_landed(true)
            .final_facing(facing),
    );
    ms
}

#[reducer]
pub fn advance_depths(ctx: &ReducerContext, timer: DepthsTimer) {
    if !crate::time::scheduler_authorized(ctx) {
        return;
    }
    ctx.db
        .game_depths_timer()
        .scheduled_id()
        .delete(timer.scheduled_id);
    if crate::instance::run_is_live(ctx, timer.instance, MAP) {
        match timer.step {
            DepthsStep::Arena(phase) => arena::advance(ctx, timer.instance, phase),
            step => bar::advance(ctx, timer.instance, step),
        }
    }
}
