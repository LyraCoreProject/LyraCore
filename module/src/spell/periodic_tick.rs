//! The exact wake of periodic effect ticks: docs/schema.md#periodic-ticks.

use spacetimedb::{reducer, table, ReducerContext, ScheduleAt, Table, Timestamp};

use super::scheduler::{is_periodic_effect, tick_due, ticks_at};
use crate::{game_aura, Aura};

/// The one wake, due at the earliest periodic effect tick still to come.
#[table(accessor = game_periodic_tick_schedule, scheduled(tick_periodic_effects))]
pub struct PeriodicTickSchedule {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
    // Realm Clock microseconds; the virtual clock parks `scheduled_at` at another time.
    pub due_micros: i64,
}

crate::outside_table_catalog!(game_periodic_tick_schedule);

/// Brings the wake forward to the Aura's next tick when it is a periodic effect's and sooner.
pub(crate) fn arm_for(ctx: &ReducerContext, aura: &Aura) {
    if is_periodic_effect(aura) {
        arm(ctx, aura.next_tick_micros);
    }
}

fn arm(ctx: &ReducerContext, due_micros: i64) {
    let wakes = ctx.db.game_periodic_tick_schedule();
    let armed: Vec<PeriodicTickSchedule> = wakes.iter().collect();
    if armed.iter().any(|wake| wake.due_micros <= due_micros) {
        return;
    }
    for wake in armed {
        wakes.scheduled_id().delete(wake.scheduled_id);
    }
    let due = Timestamp::from_micros_since_unix_epoch(due_micros);
    wakes.insert(PeriodicTickSchedule {
        scheduled_id: 0,
        scheduled_at: crate::time::schedule_time(ctx, due),
        due_micros,
    });
}

/// Deals every periodic effect tick due now, then arms the wake at the next one.
#[reducer]
pub(crate) fn tick_periodic_effects(ctx: &ReducerContext, wake: PeriodicTickSchedule) {
    if !crate::time::scheduler_authorized(ctx) {
        return;
    }
    ctx.db
        .game_periodic_tick_schedule()
        .scheduled_id()
        .delete(wake.scheduled_id);
    crate::native::aura::relay_scope(ctx, || tick_in_scope(ctx, wake.due_micros.max(1)));
}

// No periodic effect falls due before the wake, so the Aura pass alone deals what an Operator's SQL
// or an older Module left overdue.
fn tick_in_scope(ctx: &ReducerContext, wake_due_micros: i64) {
    let now = crate::time::now(ctx);
    let now_micros = now.to_micros_since_unix_epoch();
    let auras = ctx.db.game_aura();
    let mut due: Vec<Aura> = auras
        .by_next_tick()
        .filter(wake_due_micros..=now_micros)
        .filter(|aura| is_periodic_effect(aura) && ticks_at(aura, now))
        .filter(|aura| !super::ground_area::gave(ctx, aura.id))
        .collect();
    if !due.is_empty() {
        super::channel_cost::charge_per_second_costs(ctx, &mut due, now_micros);
        tick_due(ctx, due).apply(ctx);
    }
    let next = auras
        .by_next_tick()
        .filter((now_micros + 1)..)
        .find(is_periodic_effect);
    if let Some(next) = next {
        arm(ctx, next.next_tick_micros);
    }
}
