//! vmangos ScourgeInvasionEvent::HandleDefendedZones and UpdateWorldState.
use spacetimedb::{table, ReducerContext, Table};

use super::{GameEventState, GameEventState::Active};
use crate::saved_variable;

pub(super) const INVASION: u32 = 17;
const VICTORIES: u32 = 17000;
// Azshara, Blasted Lands, Burning Steppes, Eastern Plaguelands, Tanaris, Winterspring.
const REMAINING: [u32; 6] = [17092, 17093, 17095, 17094, 17091, 17090];
const ICONS: [u32; 6] = [2260, 2261, 2262, 2264, 2263, 2259];

pub(super) fn state(ctx: &ReducerContext, entry: u32) -> GameEventState {
    milestone(entry, saved_variable::get(ctx, VICTORIES))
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
        world_states(|id| saved_variable::get(ctx, id))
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
    let states = world_states(|id| {
        if running || id == VICTORIES {
            saved_variable::get(ctx, id)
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
