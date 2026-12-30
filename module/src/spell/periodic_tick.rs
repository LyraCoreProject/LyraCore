//! The wake of periodic effect ticks: docs/schema.md#periodic-ticks.

use spacetimedb::{reducer, table, ReducerContext, ScheduleAt, Table, Timestamp};

use super::ground_area::{gave, PASS_MICROS as MAP_UPDATE_MICROS};
use super::scheduler::{needs_tick_wake, tick_due, ticks_at};
use crate::{game_aura, Aura};

/// The first 100 ms map update due for a periodic tick, Aura expiry or channel range check.
#[table(
    accessor = game_periodic_tick_schedule,
    name = "volatile_game_periodic_tick_schedule",
    scheduled(tick_periodic_effects),
)]
pub struct PeriodicTickSchedule {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
    // Earliest work due in Realm Clock microseconds, before rounding to the map update.
    pub due_micros: i64,
}

// A channel needs a distance check on every map update, even between ticks.
// Index the holder by Aura id so a recast cannot inherit a stale check.
#[table(accessor = game_channel_range, name = "volatile_game_channel_range")]
pub struct ChannelRange {
    #[primary_key]
    pub aura_id: u64,
    #[default(0i64)]
    pub next_visual_micros: i64,
}

crate::outside_table_catalog!(game_periodic_tick_schedule, game_channel_range);

/// Bring the wake forward for this Aura's next tick or channel range check.
pub(crate) fn arm_for(ctx: &ReducerContext, aura: &Aura) {
    if super::source_behavior::channel_range_target(aura)
        .is_some_and(|target| target != aura.caster_guid)
        && crate::combat::reads::spell(ctx, aura.spell_id).is_some_and(|spell| {
            spell.channelled()
                && spell.custom_flags & lyracore_shared::spell_custom::CHAN_NO_DIST_LIMIT == 0
        })
    {
        let checks = ctx.db.game_channel_range();
        if checks.aura_id().find(aura.id).is_none() {
            checks.insert(ChannelRange {
                aura_id: aura.id,
                next_visual_micros: 0,
            });
            arm(ctx, crate::time::now(ctx).to_micros_since_unix_epoch() + 1);
        }
    }
    if wakes_for(ctx, aura) {
        arm(ctx, aura.next_tick_micros);
    } else if let Some(end) = expiry_deadline(aura.eff_kind, aura.expires_at, crate::time::now(ctx))
    {
        arm(ctx, end);
    }
}

// Finite spell durations are u32 milliseconds. Permanent Auras use i64::MAX, which
// must never reach the map-update rounding arithmetic or the scheduled table.
fn expiry_deadline(kind: u8, expires: Timestamp, now: Timestamp) -> Option<i64> {
    let end = expires.to_micros_since_unix_epoch();
    let remaining = end.saturating_sub(now.to_micros_since_unix_epoch());
    (kind != super::A_STEALTH && (1..=i64::from(u32::MAX) * 1000).contains(&remaining))
        .then_some(end)
}

pub(super) fn arm_next_expiry(ctx: &ReducerContext, now: Timestamp) {
    let auras = ctx.db.game_aura();
    let limit = now
        .to_micros_since_unix_epoch()
        .saturating_add(i64::from(u32::MAX) * 1000 + 1);
    let next = earliest(limit, |before| {
        auras
            .by_expiry()
            .filter(now..Timestamp::from_micros_since_unix_epoch(before))
            .find_map(|aura| {
                expiry_deadline(aura.eff_kind, aura.expires_at, now).filter(|_| !gave(ctx, aura.id))
            })
    });
    if let Some(end) = next {
        arm(ctx, end);
    }
}

const VISUAL_INTERVAL: i64 = 800_000;

// One visual timer per channel, even when several targets carry its Auras.
pub(super) fn start_visual(ctx: &ReducerContext, caster: u64, spell: &crate::Spell) {
    if lyracore_shared::spell_custom::channel_kit(spell.custom_flags) == 0 {
        return;
    }
    let Some(aura_id) = super::control::channel_auras(ctx, caster)
        .filter(|aura| aura.spell_id == spell.spell_id)
        .map(|aura| aura.id)
        .min()
    else {
        return;
    };
    let next_visual_micros = crate::time::now(ctx).to_micros_since_unix_epoch() + VISUAL_INTERVAL;
    let checks = ctx.db.game_channel_range();
    let timer = ChannelRange {
        aura_id,
        next_visual_micros,
    };
    if checks.aura_id().find(aura_id).is_some() {
        checks.aura_id().update(timer);
    } else {
        checks.insert(timer);
    }
    arm(ctx, next_visual_micros);
}

/// The earliest time that `first_before` finds, below `limit`. A range scan yields the rows this call
/// wrote before the saved rows, so its first match alone can hide an earlier saved time.
pub(crate) fn earliest(
    limit: i64,
    mut first_before: impl FnMut(i64) -> Option<i64>,
) -> Option<i64> {
    let mut found = first_before(limit)?;
    while let Some(earlier) = first_before(found) {
        found = earlier;
    }
    Some(found)
}

/// Ground Areas have their own pass for the Auras they grant.
fn wakes_for(ctx: &ReducerContext, aura: &Aura) -> bool {
    needs_tick_wake(aura) && !gave(ctx, aura.id)
}

/// The first map update at or after `due_micros`.
fn on_map_update(due_micros: i64) -> i64 {
    (due_micros + MAP_UPDATE_MICROS - 1).div_euclid(MAP_UPDATE_MICROS) * MAP_UPDATE_MICROS
}

pub(crate) fn arm(ctx: &ReducerContext, due_micros: i64) {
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
    let _reads = crate::pass::hold_reads();
    let now = crate::time::now(ctx);
    let now_micros = now.to_micros_since_unix_epoch();
    crate::native::aura::finish_resets(ctx, now_micros);
    check_channel_ranges(ctx, now);
    let auras = ctx.db.game_aura();
    let mut due: Vec<Aura> = auras
        .by_next_tick()
        .filter(wake_due_micros..=now_micros)
        .filter(|aura| ticks_at(aura, now) && wakes_for(ctx, aura))
        .collect();
    let breaks = (!due.is_empty()).then(|| {
        super::channel_cost::charge_per_second_costs(ctx, &mut due, now_micros);
        tick_due(ctx, due)
    });
    super::scheduler::expire_due(ctx, now);
    if let Some(breaks) = breaks {
        breaks.apply(ctx);
    }
    crate::quest::channel::advance(ctx, now);
    if ctx.db.game_channel_range().count() != 0 {
        // Nothing can wake sooner than the next map update.
        arm(ctx, now_micros + 1);
        return;
    }
    arm_next_expiry(ctx, now);
    let next = earliest(i64::MAX, |before| {
        auras
            .by_next_tick()
            .filter((now_micros + 1)..before)
            .find(|aura| wakes_for(ctx, aura))
            .map(|aura| aura.next_tick_micros)
    });
    if let Some(next) = next {
        arm(ctx, next);
    }
}

fn visual_due(next: i64, now: i64, end: i64) -> bool {
    next != 0 && next <= now && now < end
}

fn check_channel_ranges(ctx: &ReducerContext, now: Timestamp) {
    use super::scheduler::{channel_aims_an_aura_away, channel_target_gone};

    let checks = ctx.db.game_channel_range();
    let mut ids: Vec<_> = checks.iter().map(|row| row.aura_id).collect();
    ids.sort_unstable();
    for id in ids {
        let Some(aura) = ctx
            .db
            .game_aura()
            .id()
            .find(id)
            .filter(|aura| aura.expires_at > now)
        else {
            checks.aura_id().delete(id);
            continue;
        };
        let spell = crate::combat::reads::spell(ctx, aura.spell_id);
        if !super::source_behavior::channel_target_in_range(ctx, &aura, spell.as_deref())
            && (!channel_target_gone(ctx, &aura) || channel_aims_an_aura_away(ctx, aura.spell_id))
        {
            checks.aura_id().delete(id);
            super::control::end_channel(ctx, aura.caster_guid, aura.spell_id);
            continue;
        }
        if let Some(mut timer) = checks.aura_id().find(id).filter(|row| {
            visual_due(
                row.next_visual_micros,
                now.to_micros_since_unix_epoch(),
                aura.expires_at.to_micros_since_unix_epoch(),
            )
        }) {
            let kit = spell.map_or(0, |spell| {
                lyracore_shared::spell_custom::channel_kit(spell.custom_flags)
            });
            if kit != 0 {
                crate::native::spell::play_visual(ctx, aura.caster_guid, kit);
            }
            timer.next_visual_micros = now.to_micros_since_unix_epoch() + VISUAL_INTERVAL;
            checks.aura_id().update(timer);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channel_visuals_wait_eight_hundred_ms_and_skip_the_final_update() {
        let due = 100_000 + VISUAL_INTERVAL;
        assert!(!visual_due(0, 900_000, 1_700_000));
        assert!(!visual_due(due, 899_999, 1_700_000));
        assert!(visual_due(due, 900_000, 1_700_000));
        assert!(visual_due(due, 1_000_000, 1_700_000));
        assert!(!visual_due(due + VISUAL_INTERVAL, 1_700_000, 1_700_000));
    }

    #[test]
    fn a_finite_buff_wakes_on_its_first_map_update_without_a_periodic_tick() {
        use crate::spell::{A_MOD_STAT, A_STEALTH};
        let at = Timestamp::from_micros_since_unix_epoch;
        let wake = |kind, end| expiry_deadline(kind, at(end), at(1_000_000)).map(on_map_update);
        assert_eq!(wake(A_MOD_STAT, 1_200_001), Some(1_300_000));
        assert_eq!(wake(A_MOD_STAT, 1_200_000), Some(1_200_000));
        assert_eq!(wake(A_MOD_STAT, 1_000_000), None);
        assert_eq!(wake(A_MOD_STAT, i64::MAX), None);
        assert_eq!(wake(A_STEALTH, 1_200_001), None);
    }

    #[test]
    fn the_earliest_time_is_found_behind_later_rows_of_the_same_call() {
        let written_then_saved = [6_500, 9_000, 3_800, 4_100, 7_000];
        let mut scans = 0;
        let found = earliest(i64::MAX, |before| {
            scans += 1;
            written_then_saved.into_iter().find(|time| *time < before)
        });
        assert_eq!(found, Some(3_800));
        assert_eq!(scans, 3);
        assert_eq!(earliest(3_800, |_| None), None);
    }

    #[test]
    fn a_tick_waits_for_the_next_map_update() {
        assert_eq!(on_map_update(1_250_000), 1_300_000);
        assert_eq!(on_map_update(1_300_000), 1_300_000);
        assert_eq!(on_map_update(1_300_001), 1_400_000);
    }
}
