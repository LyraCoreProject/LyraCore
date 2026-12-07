//! The wake of periodic effect ticks: docs/schema.md#periodic-ticks.

use spacetimedb::{reducer, table, ReducerContext, ScheduleAt, Table, Timestamp};

use super::ground_area::{gave, PASS_MICROS as MAP_UPDATE_MICROS};
use super::scheduler::{owes_last_tick, tick_due};
use crate::{game_aura, Aura};

/// The one wake, on the first 100 ms map update at or after the earliest tick owed.
#[table(accessor = game_periodic_tick_schedule, scheduled(tick_periodic_effects))]
pub struct PeriodicTickSchedule {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
    // The earliest tick owed, in Realm Clock microseconds, before rounding to the map update.
    pub due_micros: i64,
}

crate::outside_table_catalog!(game_periodic_tick_schedule);

/// Brings the wake forward to the Aura's next tick when that tick is owed and sooner.
pub(crate) fn arm_for(ctx: &ReducerContext, aura: &Aura) {
    if wakes_for(ctx, aura) {
        arm(ctx, aura.next_tick_micros);
    }
}

/// Whether the wake deals the Aura's next tick: one owed, unless a Ground Area's pass ticks it.
fn wakes_for(ctx: &ReducerContext, aura: &Aura) -> bool {
    owes_last_tick(aura) && !gave(ctx, aura.id)
}

/// The first map update at or after `due_micros`.
fn on_map_update(due_micros: i64) -> i64 {
    (due_micros + MAP_UPDATE_MICROS - 1).div_euclid(MAP_UPDATE_MICROS) * MAP_UPDATE_MICROS
}

fn arm(ctx: &ReducerContext, due_micros: i64) {
    let wakes = ctx.db.game_periodic_tick_schedule();
    let update_micros = on_map_update(due_micros);
    let armed: Vec<PeriodicTickSchedule> = wakes.iter().collect();
    if let Some(wake) = armed
        .iter()
        .find(|wake| on_map_update(wake.due_micros) <= update_micros)
    {
        if due_micros < wake.due_micros {
            let scheduled_id = wake.scheduled_id;
            if let Some(mut wake) = wakes.scheduled_id().find(scheduled_id) {
                wake.due_micros = due_micros;
                wakes.scheduled_id().update(wake);
            }
        }
        return;
    }
    for wake in armed {
        wakes.scheduled_id().delete(wake.scheduled_id);
    }
    let update = Timestamp::from_micros_since_unix_epoch(update_micros);
    wakes.insert(PeriodicTickSchedule {
        scheduled_id: 0,
        scheduled_at: crate::time::schedule_time(ctx, update),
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

// No owed tick falls due before the wake, so the Aura pass alone deals what an Operator's SQL or an
// older Module left overdue.
fn tick_in_scope(ctx: &ReducerContext, wake_due_micros: i64) {
    let now = crate::time::now(ctx);
    let now_micros = now.to_micros_since_unix_epoch();
    let auras = ctx.db.game_aura();
    let mut due: Vec<Aura> = auras
        .by_next_tick()
        .filter(wake_due_micros..=now_micros)
        .filter(|aura| wakes_for(ctx, aura))
        .collect();
    if !due.is_empty() {
        super::channel_cost::charge_per_second_costs(ctx, &mut due, now_micros);
        tick_due(ctx, due).apply(ctx);
    }
    let next = auras
        .by_next_tick()
        .filter((now_micros + 1)..)
        .find(|aura| wakes_for(ctx, aura));
    if let Some(next) = next {
        arm(ctx, next.next_tick_micros);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tick_waits_for_the_next_map_update() {
        assert_eq!(on_map_update(1_250_000), 1_300_000);
        assert_eq!(on_map_update(1_300_000), 1_300_000);
        assert_eq!(on_map_update(1_300_001), 1_400_000);
    }
}
