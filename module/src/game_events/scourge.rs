//! vmangos ScourgeInvasionEvent::HandleDefendedZones and UpdateWorldState.
use spacetimedb::{rand::Rng, table, ReducerContext, Table};

use super::{game_event, game_event_link, GameEventState, GameEventState::Active};
use crate::saved_variable::{get, SavedVariable};

pub(crate) mod cities;

pub(super) const INVASION: u32 = 17;
const VICTORIES: u32 = 17000;
// Azshara, Blasted Lands, Burning Steppes, Eastern Plaguelands, Tanaris, Winterspring.
const REMAINING: [u32; 6] = [17092, 17093, 17095, 17094, 17091, 17090];
const ICONS: [u32; 6] = [2260, 2261, 2262, 2264, 2263, 2259];

// HardcodedEvents.cpp invasionPoints, indexed by local event 90..=95.
// The opening wave uses OnEnable order. Later passes use invasionPoints order.
const ZONES: [u32; 6] = [618, 440, 16, 4, 139, 46];
const OPENING: [u32; 6] = [91, 93, 94, 95, 90, 92];
const LAST_ZONE: u32 = 17001;

fn save(ctx: &ReducerContext, variable_id: u32, value: u32) {
    SavedVariable { variable_id, value }.save(ctx);
}

fn defer(ctx: &ReducerContext, zone: u32, now: u32) {
    save(
        ctx,
        VICTORIES + zone,
        now.saturating_add(ctx.rng().gen_range(2700..=3600)),
    );
}

pub(super) fn state(ctx: &ReducerContext, entry: u32) -> GameEventState {
    let wins = get(ctx, VICTORIES);
    if (90..=95).contains(&entry) {
        return super::active_if(wins < 150 && get(ctx, VICTORIES + entry) > 0);
    }
    milestone(entry, wins)
}

#[derive(Debug, PartialEq)]
enum Attack {
    Wait,
    Defer,
    Start(u32),
}

fn attack(
    entry: u32,
    now: u32,
    due: u32,
    last: u32,
    active: usize,
    opening: bool,
    wins: u32,
) -> Attack {
    if now < due {
        return Attack::Wait;
    }
    if !opening && now > due && active >= 2 {
        return Attack::Defer;
    }
    if last == ZONES[(entry - 90) as usize] || (active >= 2 && wins > 0) {
        return Attack::Wait;
    }
    Attack::Start(if entry <= 91 { 3 } else { 2 })
}

pub(super) fn progress(ctx: &ReducerContext, now: u32) {
    if !super::script_enabled(ctx, INVASION) {
        return;
    }
    let wins = get(ctx, VICTORIES);
    if wins >= 150 {
        return;
    }
    let last = get(ctx, LAST_ZONE);
    let counts = [90, 91, 92, 93, 94, 95].map(|entry| get(ctx, VICTORIES + entry));
    let mut active = counts.iter().filter(|&&n| n > 0).count();
    let opening = active == 0 && wins == 0;
    let order = if opening {
        OPENING
    } else {
        [90, 91, 92, 93, 94, 95]
    };
    for entry in order {
        let remaining = counts[(entry - 90) as usize];
        if remaining != 0
            || ctx
                .db
                .game_event()
                .event_entry()
                .find(entry)
                .is_none_or(|row| row.length_mins == 0)
            || super::operator_hold(ctx, entry) == Some(false)
        {
            continue;
        }
        let zone = ZONES[(entry - 90) as usize];
        match attack(
            entry,
            now,
            get(ctx, VICTORIES + zone),
            last,
            active,
            opening,
            wins,
        ) {
            Attack::Wait => (),
            Attack::Defer => defer(ctx, zone, now),
            Attack::Start(count) => {
                save(ctx, VICTORIES + entry, count);
                active += 1;
            }
        }
    }
}

// Each outdoor health spawn has exactly one positive local event link.
// Use the source placement, even when the helper is above the terrain.
pub(crate) fn necropolis_destroyed(ctx: &ReducerContext, source: u64) {
    let Some(link) = ctx
        .db
        .game_event_link()
        .by_spawn()
        .filter(source)
        .find(|link| !link.while_inactive && (90..=95).contains(&link.event_entry))
    else {
        return;
    };
    if !super::running(ctx, INVASION) || !super::running(ctx, link.event_entry) {
        return;
    }
    let key = VICTORIES + link.event_entry;
    let Some(left) = get(ctx, key).checked_sub(1) else {
        return;
    };
    save(ctx, key, left);
    if left == 0 {
        let zone = ZONES[(link.event_entry - 90) as usize];
        defer(ctx, zone, crate::time::now_secs(ctx) as u32);
        save(ctx, LAST_ZONE, zone);
        save(ctx, VICTORIES, get(ctx, VICTORIES).saturating_add(1));
    }
}

pub(super) fn zone_changed(ctx: &ReducerContext, entry: u32, active: bool) {
    crate::weather::invasion(ctx, ZONES[(entry - 90) as usize], active);
}

pub(crate) fn storm(ctx: &ReducerContext, zone: u32) -> bool {
    ZONES
        .iter()
        .position(|&id| id == zone)
        .is_some_and(|i| super::running(ctx, 90 + i as u32))
}

fn milestone(entry: u32, victories: u32) -> GameEventState {
    let running = match entry {
        INVASION => victories < 150,
        96 => (50..100).contains(&victories),
        97 => (100..150).contains(&victories),
        98 | 99 => victories >= 150,
        _ => false,
    };
    if running {
        Active
    } else {
        GameEventState::Inactive
    }
}

fn world_states(read: impl Fn(u32) -> u32) -> Vec<(u32, i32)> {
    let counts = REMAINING.map(|id| read(id) as i32);
    let mut states = Vec::with_capacity(13);
    states.extend(
        ICONS
            .into_iter()
            .zip(counts.map(|count| i32::from(count > 0))),
    );
    states.push((2219, read(VICTORIES) as i32));
    states.extend((2279..=2284).zip(counts));
    states
}

pub(crate) fn initial(ctx: &ReducerContext) -> Vec<(u32, i32)> {
    if super::running(ctx, INVASION) {
        world_states(|id| get(ctx, id))
    } else {
        Vec::new()
    }
}

/// Last counters sent to players. A pass can observe several saved variable writes at once.
#[table(accessor = game_invasion_update)]
pub struct InvasionUpdate {
    #[primary_key]
    pub event_entry: u32,
    pub counts: Vec<i32>,
}

crate::outside_table_catalog!(game_invasion_update);

fn counters_changed(previous: Option<&[i32]>, counts: &[i32]) -> bool {
    match previous {
        Some(old) => old != counts,
        None => counts.iter().any(|&value| value != 0),
    }
}

pub(super) fn follow(ctx: &ReducerContext, running: bool) {
    let updates = ctx.db.game_invasion_update();
    let previous = updates.event_entry().find(INVASION);
    if !running && previous.is_none() {
        return;
    }
    cities::follow(ctx, running);
    let states = world_states(|id| {
        if running || id == VICTORIES {
            get(ctx, id)
        } else {
            0
        }
    });
    let counts: Vec<_> = states[ICONS.len()..]
        .iter()
        .map(|&(_, value)| value)
        .collect();
    let changed = counters_changed(previous.as_ref().map(|old| old.counts.as_slice()), &counts);
    if !running {
        for zone in ZONES {
            save(ctx, VICTORIES + zone, crate::time::now_secs(ctx) as u32);
        }
        for count in REMAINING {
            save(ctx, count, 0);
        }
        updates.event_entry().delete(INVASION);
    } else if previous.is_none() || changed {
        let row = InvasionUpdate {
            event_entry: INVASION,
            counts,
        };
        if previous.is_some() {
            updates.event_entry().update(row);
        } else {
            updates.insert(row);
        }
    }
    if changed {
        crate::native::environment::broadcast_world_states(ctx, &states);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opening_wave_and_reinforcements_respect_capacity_and_cooldowns() {
        assert_eq!(
            OPENING.map(|event| attack(event, 50, 50, 0, 2, true, 0)),
            [
                Attack::Start(3),
                Attack::Start(2),
                Attack::Start(2),
                Attack::Start(2),
                Attack::Start(3),
                Attack::Start(2)
            ]
        );
        assert_eq!(attack(91, 50, 50, 440, 0, false, 1), Attack::Wait);
        assert_eq!(attack(91, 50, 51, 0, 1, false, 1), Attack::Wait);
        assert_eq!(attack(91, 50, 50, 0, 1, false, 1), Attack::Start(3));
        assert_eq!(attack(91, 50, 50, 0, 2, false, 1), Attack::Wait);
        assert_eq!(attack(91, 51, 50, 0, 2, false, 1), Attack::Defer);
    }

    #[test]
    fn only_a_change_to_victories_or_remaining_counts_broadcasts() {
        let empty = [0; 7];
        let attacked = [0, 0, 0, 2, 0, 0, 0];
        let defended = [1, 0, 0, 0, 0, 0, 0];
        assert!(!counters_changed(None, &empty));
        assert!(counters_changed(None, &attacked));
        assert!(!counters_changed(Some(&attacked), &attacked));
        assert!(counters_changed(Some(&attacked), &empty));
        assert!(counters_changed(Some(&empty), &defended));
    }

    #[test]
    fn victories_replace_each_milestone_and_finish_both_completion_events() {
        for (won, expected) in [
            (49, vec![17]),
            (50, vec![17, 96]),
            (99, vec![17, 96]),
            (100, vec![17, 97]),
            (149, vec![17, 97]),
            (150, vec![98, 99]),
            (151, vec![98, 99]),
        ] {
            let active: Vec<_> = [17, 96, 97, 98, 99]
                .into_iter()
                .filter(|&entry| milestone(entry, won) == Active)
                .collect();
            assert_eq!(active, expected);
        }
    }

    #[test]
    fn invasion_icons_and_counts_follow_player_packet_order() {
        let states = world_states(|id| match id {
            17000 => 51,
            17094 => 0,
            _ => id - 17089,
        });
        assert_eq!(
            states,
            [
                (2260, 1),
                (2261, 1),
                (2262, 1),
                (2264, 0),
                (2263, 1),
                (2259, 1),
                (2219, 51),
                (2279, 3),
                (2280, 4),
                (2281, 6),
                (2282, 0),
                (2283, 2),
                (2284, 1),
            ]
        );
    }
}
