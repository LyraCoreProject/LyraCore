//! HardcodedEvents.cpp ElementalInvasion and DragonsOfNightmare.
use spacetimedb::{
    rand::{seq::SliceRandom, Rng},
    table, ReducerContext, Table, TimeDuration,
};

use super::{
    active_if, game_event_link, mail::game_event_started, running, script_enabled, GameEventState,
};
use crate::{
    game_creature_spawn, game_world_entity,
    saved_variable::{game_saved_variable, get, SavedVariable},
};

const DAY: u32 = 86_400;
const NEXT_INVASION: u32 = 30016;
const NEXT_DRAGONS: u32 = 30002;
const DRAGON_DELAY: u32 = 30001;
const DRAGONS: [u32; 4] = [14887, 14888, 14889, 14890];

// The reference keeps its hourly increase timer on the rift AI. All rifts
// of one element share the same stage and kill count.
#[table(accessor = game_rift_stage)]
pub struct RiftStage {
    #[primary_key]
    pub event_entry: u32,
    pub since: u32,
}
crate::outside_table_catalog!(game_rift_stage);

fn save(ctx: &ReducerContext, variable_id: u32, value: u32) {
    SavedVariable { variable_id, value }.save(ctx);
}

fn read_or(ctx: &ReducerContext, id: u32, default: u32) -> u32 {
    ctx.db
        .game_saved_variable()
        .variable_id()
        .find(id)
        .map_or(default, |row| row.value)
}

// boss_dragon_of_nightmare.cpp GetDrakeVar keys the permutation by the
// original template. The placement keeps its guid and its original entry.
pub(crate) fn dragon_entry(ctx: &ReducerContext, original: u32) -> Option<u32> {
    permutation(original, |id| get(ctx, id))
}

fn permutation(original: u32, read: impl FnOnce(u32) -> u32) -> Option<u32> {
    let slot = DRAGONS.iter().position(|&entry| entry == original)?;
    let entry = read(30004 + slot as u32);
    (entry != original && DRAGONS.contains(&entry)).then_some(entry)
}

fn dragons(ctx: &ReducerContext) -> Option<Vec<crate::CreatureSpawn>> {
    let mut spawns: Vec<_> = ctx
        .db
        .game_event_link()
        .by_event()
        .filter(66u32)
        .filter(|link| !link.while_inactive)
        .filter_map(|link| ctx.db.game_creature_spawn().guid().find(link.spawn_guid))
        .filter(|spawn| DRAGONS.contains(&spawn.entry))
        .collect();
    spawns.sort_unstable_by_key(|spawn| spawn.entry);
    spawns
        .iter()
        .map(|spawn| spawn.entry)
        .eq(DRAGONS)
        .then_some(spawns)
}

pub(super) fn due(ctx: &ReducerContext, entry: u32, now: i64) -> bool {
    match entry {
        13 => i64::from(get(ctx, NEXT_INVASION)) < now,
        66 => i64::from(get(ctx, NEXT_DRAGONS)) < now && dragons(ctx).is_some(),
        _ => false,
    }
}

// Events order the elements fire, air, earth, water. Saved variables order
// them fire, water, earth, air.
fn offset(entry: u32) -> u32 {
    [0, 3, 2, 1][(entry % 4) as usize]
}

fn visible(entry: u32, stage: u32, delay: u32) -> bool {
    if entry < 72 {
        stage < 6
    } else {
        stage == 5 || (stage == 6 && delay > 0)
    }
}

pub(super) fn element(ctx: &ReducerContext, entry: u32) -> GameEventState {
    let i = offset(entry);
    active_if(visible(
        entry,
        get(ctx, 30008 + i),
        read_or(ctx, 30017 + i, 3),
    ))
}

fn advance_rifts(ctx: &ReducerContext, now: u32) {
    let clocks = ctx.db.game_rift_stage();
    let mut finished = true;
    for event_entry in 68..=71 {
        let i = offset(event_entry);
        let stage = read_or(ctx, 30008 + i, 1);
        let delay = read_or(ctx, 30017 + i, 3);
        if stage == 6 {
            clocks.event_entry().delete(event_entry);
            if delay > 0 {
                finished = false;
                save(ctx, 30017 + i, delay - 1);
            }
            continue;
        }
        finished = false;
        if stage >= 5 {
            continue;
        }
        let clock = clocks.event_entry().find(event_entry);
        let elapsed = clock
            .as_ref()
            .is_some_and(|row| now.saturating_sub(row.since) >= 3600);
        let advance = elapsed || get(ctx, 30012 + i) >= 50;
        if advance {
            save(ctx, 30008 + i, stage + 1);
            save(ctx, 30012 + i, 0);
        }
        let row = RiftStage {
            event_entry,
            since: now,
        };
        if clock.is_none() {
            clocks.insert(row);
        } else if advance {
            clocks.event_entry().update(row);
        }
    }
    if finished {
        save(
            ctx,
            NEXT_INVASION,
            now.saturating_add(ctx.rng().gen_range(2 * DAY..=4 * DAY)),
        );
        for i in 0..4 {
            save(ctx, 30008 + i, 1);
            save(ctx, 30012 + i, 0);
            save(ctx, 30017 + i, 3);
        }
    }
}

fn advance_dragons(ctx: &ReducerContext, now: u32) {
    let Some(spawns) = dragons(ctx) else { return };
    let clock = crate::time::now(ctx);
    let mut all_dead = true;
    for mut spawn in spawns {
        if let Some(entity) = ctx.db.game_world_entity().guid().find(spawn.guid) {
            all_dead &= entity.dead;
        } else if spawn.respawn_at > clock && !crate::time::is_never(ctx, spawn.respawn_at) {
            // After corpse decay, keep the finite death timer distinct from
            // an unarmed placement. Ending the event clears it for next time.
            if spawn.respawn_at.to_micros_since_unix_epoch() - clock.to_micros_since_unix_epoch()
                < i64::from(DAY) * 1_000_000
            {
                spawn.respawn_at = clock
                    .checked_add(TimeDuration::from_micros(7 * i64::from(DAY) * 1_000_000))
                    .unwrap_or(spawn.respawn_at);
                ctx.db.game_creature_spawn().guid().update(spawn);
            }
        } else {
            all_dead = false;
        }
    }
    if !all_dead {
        return;
    }
    let delay = read_or(ctx, DRAGON_DELAY, 20);
    if delay > 0 {
        save(ctx, DRAGON_DELAY, delay - 1);
        return;
    }
    save(ctx, DRAGON_DELAY, 20);
    save(
        ctx,
        NEXT_DRAGONS,
        now.saturating_add(ctx.rng().gen_range(4 * DAY..=7 * DAY)),
    );
    let mut order = DRAGONS;
    order.shuffle(&mut ctx.rng());
    for (id, entry) in (30004..).zip(order) {
        save(ctx, id, entry);
    }
}

pub(super) fn progress(ctx: &ReducerContext, now: u32) {
    let started = ctx.db.game_event_started();
    if started.event_entry().find(13u32).is_some() && script_enabled(ctx, 13) && running(ctx, 13) {
        advance_rifts(ctx, now);
    }
    if started.event_entry().find(66u32).is_some() && script_enabled(ctx, 66) && running(ctx, 66) {
        advance_dragons(ctx, now);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_dragon_uses_its_original_slot_in_the_saved_permutation() {
        for (slot, original) in DRAGONS.into_iter().enumerate() {
            let next = DRAGONS[(slot + 1) % 4];
            assert_eq!(
                permutation(original, |id| {
                    assert_eq!(id, 30004 + slot as u32);
                    next
                }),
                Some(next)
            );
            assert_eq!(permutation(original, |_| 0), None);
            assert_eq!(permutation(original, |_| original), None);
        }
        assert_eq!(permutation(1, |_| unreachable!()), None);
    }

    #[test]
    fn a_defeated_boss_outlasts_its_rift_only_during_loot_delay() {
        for (rift, i) in [(68, 0), (69, 3), (70, 2), (71, 1)] {
            let boss = rift + 4;
            assert_eq!(offset(rift), i);
            assert_eq!(offset(boss), i);
            assert!(visible(rift, 4, 3));
            assert!(!visible(boss, 4, 3));
            assert!(visible(rift, 5, 3));
            assert!(visible(boss, 5, 3));
            assert!(!visible(rift, 6, 3));
            assert!(visible(boss, 6, 1));
            assert!(!visible(boss, 6, 0));
        }
    }
}
