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
/// Eight creature passes are a second. A little less, so that a pass that runs early still looks.
const LOOK_MICROS: i64 = 950_000;

/// When a Shard at full pace looks for a Character, and since when it has found none.
#[derive(Clone, Copy)]
struct Watch {
    empty_since: Option<i64>,
    next_look: i64,
}

impl Watch {
    const NEW: Self = Self {
        empty_since: None,
        next_look: 0,
    };

    fn saw_character(&mut self, now: i64) {
        self.empty_since = None;
        self.next_look = now + LOOK_MICROS;
    }

    /// Whether the Shard has been empty for long enough to doze.
    fn saw_nobody(&mut self, now: i64) -> bool {
        let doze_at = *self.empty_since.get_or_insert(now) + EMPTY_BEFORE_DOZE_MICROS;
        self.next_look = doze_at.min(now + LOOK_MICROS);
        now >= doze_at
    }
}

thread_local! {
    static WATCH: Cell<Watch> = const { Cell::new(Watch::NEW) };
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
    let slow = dozing(creature_pass);
    if !slow && !whole_world_every(creature_pass, SLICED_TICK_MICROS) {
        return;
    }
    let now = crate::time::now(ctx).to_micros_since_unix_epoch();
    let mut watch = WATCH.get();
    if !slow && now < watch.next_look {
        return;
    }
    if AwakeCells::character_here(ctx) {
        watch.saw_character(now);
        WATCH.set(watch);
        return wake(ctx);
    }
    if slow {
        return crate::spell::aura_pass(ctx);
    }
    let long_empty = watch.saw_nobody(now);
    WATCH.set(watch);
    if long_empty {
        doze(ctx);
    }
}

pub(crate) fn doze(ctx: &ReducerContext) {
    forget_empty_time();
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

/// Ends a doze, and lets the 60 seconds before the next one begin again.
pub(crate) fn wake(ctx: &ReducerContext) {
    forget_empty_time();
    if is_dozing(ctx) {
        arm_creature_tick(ctx, TimeDuration::from_micros(SLICED_TICK_MICROS));
        crate::seed::arm_melee_and_aura_passes(ctx);
    }
}

fn forget_empty_time() {
    WATCH.set(Watch {
        empty_since: None,
        ..WATCH.get()
    });
}

/// The part of the stopped melee pass that is due with nobody here. It needs an open pass.
pub(crate) fn advance_objects(ctx: &ReducerContext) {
    crate::vmap::with_query_cache(|| {
        crate::nav::with_cell_cache(|| crate::gameobject::lifecycle::advance_deadlines(ctx))
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs creature passes until the Shard dozes, and returns the times of the looks.
    fn looks(left_at: i64) -> Vec<i64> {
        let mut watch = Watch::NEW;
        let mut looks = Vec::new();
        for now in (0i64..).step_by(SLICED_TICK_MICROS as usize) {
            if now < watch.next_look {
                continue;
            }
            looks.push(now);
            if now < left_at {
                watch.saw_character(now);
            } else if watch.saw_nobody(now) {
                break;
            }
        }
        looks
    }

    #[test]
    fn a_shard_at_full_pace_looks_for_a_character_once_a_second() {
        let looks = looks(20_000_001);
        assert!(looks.windows(2).all(|pair| pair[1] - pair[0] == 1_000_000));
    }

    #[test]
    fn a_shard_dozes_60_to_61_seconds_after_its_last_character() {
        for left_at in (20_000_000..22_000_000).step_by(62_500) {
            let dozed_at = *looks(left_at).last().unwrap();
            let empty = dozed_at - left_at;
            assert!((60_000_000..=61_000_000).contains(&empty), "{empty}");
        }
    }
}
