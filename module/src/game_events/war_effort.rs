//! vmangos world_event_wareffort.cpp, BuildWarEffortWorldStates.
use spacetimedb::ReducerContext;

pub(crate) fn append(ctx: &ReducerContext, states: &mut Vec<(u32, i32)>) {
    if super::running(ctx, 84) {
        objectives(
            states,
            |variable| crate::saved_variable::get(ctx, variable),
            |event| super::running(ctx, event),
        );
    }
}

fn objectives(
    states: &mut Vec<(u32, i32)>,
    stock: impl Fn(u32) -> u32,
    active: impl Fn(u32) -> bool,
) {
    // Alliance then Horde for each objective. Stock variable, current and goal states, goal.
    for (variable, current, required, goal) in [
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
    ] {
        states.extend([(current, stock(variable) as i32), (required, goal)]);
    }
    // Shared stock uses consecutive saved variables, Alliance first.
    for (variable, alliance, horde, required, goal) in [
        (30024, 1997, 2018, 1998, 90_000),
        (30026, 2053, 2054, 2055, 26_000),
        (30028, 2069, 2070, 2071, 80_000),
        (30030, 2101, 2102, 2103, 17_000),
        (30032, 2088, 2089, 2090, 400_000),
    ] {
        states.extend([
            (alliance, stock(variable) as i32),
            (horde, stock(variable + 1) as i32),
            (required, goal),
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
