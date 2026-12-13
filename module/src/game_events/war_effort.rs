//! vmangos WarEffortEvent and BuildWarEffortWorldStates.
use spacetimedb::ReducerContext;

use super::{active_if, GameEventState};
use crate::saved_variable::{get, SavedVariable};

pub(super) const CAMPAIGN: u32 = 84;
const STAGE: u32 = 30050;
const TRANSITION: u32 = 30051;
const GONG: u32 = 30052;
const HIVE_REWARD: u32 = 30055;
const COMPLETE: u32 = 12;

// Alliance then Horde for each objective. Stock variable, current and goal states, goal.
const FACTION: [(u32, u32, u32, u32); 20] = [
    (3575, 2002, 2003, 28_000),
    (3576, 2005, 2006, 22_000),
    (12359, 2011, 2012, 24_000),
    (3860, 2008, 2009, 18_000),
    (8836, 2057, 2058, 20_000),
    (2447, 2021, 2020, 96_000),
    (3820, 2047, 2048, 33_000),
    (4625, 2050, 2051, 19_000),
    (2318, 2060, 2061, 180_000),
    (4234, 2066, 2067, 60_000),
    (2319, 2063, 2064, 110_000),
    (8170, 2073, 2074, 60_000),
    (12210, 2098, 2099, 20_000),
    (12209, 2095, 2096, 10_000),
    (5095, 2092, 2093, 14_000),
    (13935, 2105, 2106, 10_000),
    (1251, 2076, 2077, 800_000),
    (3530, 2079, 2080, 250_000),
    (6450, 2082, 2083, 600_000),
    (8544, 2085, 2086, 250_000),
];
// Item, Alliance stock variable (Horde follows), current states, goal state and goal.
const SHARED: [(u32, u32, u32, u32, u32, u32); 5] = [
    (2840, 30024, 1997, 2018, 1998, 90_000),
    (8831, 30026, 2053, 2054, 2055, 26_000),
    (4304, 30028, 2069, 2070, 2071, 80_000),
    (6887, 30030, 2101, 2102, 2103, 17_000),
    (14529, 30032, 2088, 2089, 2090, 400_000),
];

fn collected(read: impl Fn(u32) -> u32) -> bool {
    FACTION.into_iter().all(|(id, _, _, goal)| read(id) >= goal)
        && SHARED
            .into_iter()
            .all(|(_, id, _, _, _, goal)| read(id) >= goal && read(id + 1) >= goal)
}

// HardcodedEvents.cpp warEffortStageEvents. Transport days accumulate.
fn required(entry: u32, stage: u32, rewards: u32) -> bool {
    match entry {
        CAMPAIGN => stage < COMPLETE,
        22 => stage <= 6,
        52 => stage <= COMPLETE,
        53 => (1..=COMPLETE).contains(&stage),
        54..=58 => (entry - 52..=11).contains(&stage),
        59 => stage == 10,
        61 => stage == 11,
        62..=64 => stage < COMPLETE && rewards & [1, 4, 2][(entry - 62) as usize] != 0,
        65 => (9..=11).contains(&stage),
        83 => stage <= 7,
        85 => (7..=11).contains(&stage),
        86 => stage == COMPLETE,
        _ => false,
    }
}

pub(super) fn state(ctx: &ReducerContext, entry: u32) -> GameEventState {
    let rewards = if (62..=64).contains(&entry) {
        get(ctx, HIVE_REWARD)
    } else {
        0
    };
    active_if(required(entry, get(ctx, STAGE), rewards))
}

fn ready(stage: u32, now: u32, changed: u32, gong: u32, stocked: impl FnOnce() -> bool) -> bool {
    let elapsed = now.saturating_sub(changed);
    match stage {
        0 => stocked(),
        1 => elapsed > 600,
        2..=6 => elapsed > 86_400,
        7 => gong != 0,
        8 => true,
        9 | 10 => elapsed > 14_400,
        11 => now.saturating_sub(gong) > 36_000,
        _ => false,
    }
}

pub(super) fn progress(ctx: &ReducerContext, now: u32) {
    let stage = get(ctx, STAGE);
    let gong = get(ctx, GONG);
    if ready(stage, now, get(ctx, TRANSITION), gong, || {
        collected(|id| get(ctx, id))
    }) {
        if stage == 8 && gong == 0 {
            SavedVariable {
                variable_id: GONG,
                value: now,
            }
            .save(ctx);
        }
        for (variable_id, value) in [(STAGE, stage + 1), (TRANSITION, now)] {
            SavedVariable { variable_id, value }.save(ctx);
        }
    }
}

pub(crate) fn append(ctx: &ReducerContext, states: &mut Vec<(u32, i32)>) {
    if super::running(ctx, CAMPAIGN) {
        objectives(
            states,
            |variable| get(ctx, variable),
            |event| super::running(ctx, event),
        );
    }
}

/// Current world state, stock and goal for one collector. Shared stock belongs
/// to the collector's faction, while the greeting follows the visiting player.
pub(crate) fn collector_stock(
    ctx: &ReducerContext,
    item: u32,
    faction: u32,
) -> Option<(u32, u32, u32)> {
    let (variable, state, goal) = if let Some((_, variable, alliance, horde, _, goal)) =
        SHARED.into_iter().find(|row| row.0 == item)
    {
        if matches!(faction, 12 | 55 | 80 | 875) {
            (variable, alliance, goal)
        } else {
            (variable + 1, horde, goal)
        }
    } else {
        let (_, state, _, goal) = FACTION.into_iter().find(|row| row.0 == item)?;
        (item, state, goal)
    };
    Some((state, crate::saved_variable::get(ctx, variable), goal))
}

fn objectives(
    states: &mut Vec<(u32, i32)>,
    stock: impl Fn(u32) -> u32,
    active: impl Fn(u32) -> bool,
) {
    for (variable, current, required, goal) in FACTION {
        states.extend([(current, stock(variable) as i32), (required, goal as i32)]);
    }
    for (_, variable, alliance, horde, required, goal) in SHARED {
        states.extend([
            (alliance, stock(variable) as i32),
            (horde, stock(variable + 1) as i32),
            (required, goal as i32),
        ]);
    }
    if let Some(event) = (54..=58).rev().find(|&event| active(event)) {
        states.push((2113, (59 - event) as i32));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_factions_must_finish_before_the_five_transport_days() {
        assert!(!collected(|id| if id == 30033 {
            399_999
        } else {
            u32::MAX
        }));
        assert!(collected(|_| u32::MAX));
        for (stage, delay) in [(1, 600), (2, 86400), (6, 86400), (9, 14400), (10, 14400)] {
            assert!(!ready(stage, delay + 5, 5, 0, || unreachable!()));
            assert!(ready(stage, delay + 6, 5, 0, || unreachable!()));
        }
        for stage in 2..=6 {
            assert_eq!(
                (54..=58).filter(|&id| required(id, stage, 0)).count() as u32,
                stage - 1
            );
        }
    }

    #[test]
    fn the_gong_opens_the_gate_and_times_the_end_of_battle() {
        assert!(!ready(7, 100, 0, 0, || false));
        assert!(ready(7, 100, 0, 100, || false));
        assert!(required(83, 7, 0));
        assert!(!required(83, 8, 0));
        assert!(required(64, 9, 2));
        assert!(!required(63, 9, 2));
        assert!(!ready(11, 36100, 30000, 100, || false));
        assert!(ready(11, 36101, 30000, 100, || false));
        assert_eq!(
            (1..=86)
                .filter(|&id| required(id, 12, 7))
                .collect::<Vec<_>>(),
            [52, 53, 86]
        );
    }

    #[test]
    fn faction_and_shared_stock_precede_the_latest_transport_day() {
        let mut states = vec![(1581, 2)];
        objectives(&mut states, |id| id, |_| false);
        assert_eq!(states.len(), 56);
        assert_eq!(
            &states[..5],
            &[
                (1581, 2),
                (2002, 3575),
                (2003, 28000),
                (2005, 3576),
                (2006, 22000)
            ]
        );
        assert_eq!(
            &states[41..44],
            &[(1997, 30024), (2018, 30025), (1998, 90000)]
        );
        assert_eq!(states.last(), Some(&(2090, 400000)));
        for day in 1..=5 {
            states.clear();
            objectives(&mut states, |_| 0, |event| event <= 53 + day);
            assert_eq!(states.len(), 56);
            assert_eq!(states.last(), Some(&(2113, 6 - day as i32)));
        }
    }
}
