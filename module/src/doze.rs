//! A Shard without a Character dozes: its creatures stand still. See docs/schema.md#a-dozing-shard.

use std::cell::Cell;

use spacetimedb::{ReducerContext, ScheduleAt, Table, TimeDuration};

use crate::creatures::tick::{
    arm_creature_tick, game_creature_move_schedule, AwakeCells, CreatureMoveSchedule,
};
use crate::creatures::{GLOBAL_TICK_INSTANCE, SLICED_TICK_MICROS};
use crate::{game_aura_schedule, game_melee_schedule};

const DOZE_MICROS: i64 = 4_000_000;
const EMPTY_BEFORE_DOZE_MICROS: i64 = 60_000_000;

thread_local! {
    static EMPTY_SINCE: Cell<Option<i64>> = const { Cell::new(None) };
}

pub(crate) fn dozing(creature_pass: &CreatureMoveSchedule) -> bool {
    whole_world_every(creature_pass, DOZE_MICROS)
}

pub(crate) fn is_dozing(ctx: &ReducerContext) -> bool {
    let timers = ctx.db.game_creature_move_schedule();
    let dozes = timers.iter().any(|timer| dozing(&timer));
    dozes
}

fn whole_world_every(creature_pass: &CreatureMoveSchedule, micros: i64) -> bool {
    let ScheduleAt::Interval(every) = creature_pass.scheduled_at else {
        return false;
    };
    creature_pass.instance_id == GLOBAL_TICK_INSTANCE && every.to_micros() == micros
}

/// Runs after each creature pass, so a wake that was missed lasts one slow pass.
pub(crate) fn settle(ctx: &ReducerContext, creature_pass: &CreatureMoveSchedule) {
    if AwakeCells::character_here(ctx) {
        return wake(ctx);
    }
    if dozing(creature_pass) {
        return crate::spell::aura_pass(ctx);
    }
    let now = crate::time::now(ctx).to_micros_since_unix_epoch();
    let since = EMPTY_SINCE.get().unwrap_or(now);
    EMPTY_SINCE.set(Some(since));
    let full_pace = whole_world_every(creature_pass, SLICED_TICK_MICROS);
    if full_pace && now - since >= EMPTY_BEFORE_DOZE_MICROS {
        doze(ctx);
    }
}

pub(crate) fn doze(ctx: &ReducerContext) {
    EMPTY_SINCE.set(None);
    arm_creature_tick(ctx, TimeDuration::from_micros(DOZE_MICROS));
    // Removed, not slowed: after a step back, the repair of 0.1.0 arms a missing timer and keeps a
    // slow one.
    let melee = ctx.db.game_melee_schedule();
    for timer in melee.iter().collect::<Vec<_>>() {
        melee.delete(timer);
    }
    let auras = ctx.db.game_aura_schedule();
    for timer in auras.iter().collect::<Vec<_>>() {
        auras.delete(timer);
    }
}

pub(crate) fn wake(ctx: &ReducerContext) {
    EMPTY_SINCE.set(None);
    if is_dozing(ctx) {
        arm_creature_tick(ctx, TimeDuration::from_micros(SLICED_TICK_MICROS));
        crate::seed::arm_melee_and_aura_passes(ctx);
    }
}

/// The part of the stopped melee pass that is due with nobody here. It needs an open pass.
pub(crate) fn advance_objects(ctx: &ReducerContext) {
    crate::vmap::with_query_cache(|| {
        crate::nav::with_cell_cache(|| crate::gameobject::lifecycle::advance_deadlines(ctx))
    });
}
