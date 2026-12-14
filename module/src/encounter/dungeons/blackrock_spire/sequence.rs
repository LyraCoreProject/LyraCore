use super::*;
use spacetimedb::{reducer, table, ScheduleAt, SpacetimeType, Table, TimeDuration};

#[derive(SpacetimeType, Clone, Copy, PartialEq, Debug)]
pub enum SpireStep {
    Ogres(u32),
    SpearReady(u32),
    CheckBanner(u32),
}

#[table(accessor = game_spire_timer, scheduled(advance_spire))]
pub struct SpireTimer {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
    #[index(btree)]
    pub instance: u64,
    pub step: SpireStep,
}
crate::outside_table_catalog!(game_spire_timer);

pub(in crate::encounter) fn clear_sequences(ctx: &ReducerContext, instance: u64) {
    ctx.db.game_spire_timer().instance().delete(instance);
}

pub(super) fn later(ctx: &ReducerContext, instance: u64, ms: u32, step: SpireStep) {
    let now = crate::time::now(ctx);
    let due = now
        .checked_add(TimeDuration::from_micros(i64::from(ms) * 1000))
        .unwrap_or(now);
    ctx.db.game_spire_timer().insert(SpireTimer {
        scheduled_id: 0,
        scheduled_at: crate::time::schedule_time(ctx, due),
        instance,
        step,
    });
}

#[reducer]
pub fn advance_spire(ctx: &ReducerContext, timer: SpireTimer) {
    if !crate::time::scheduler_authorized(ctx) {
        return;
    }
    ctx.db
        .game_spire_timer()
        .scheduled_id()
        .delete(timer.scheduled_id);
    if crate::instance::run_is_live(ctx, timer.instance, MAP) {
        match timer.step {
            step => urok::advance(ctx, timer.instance, step),
        }
    }
}
