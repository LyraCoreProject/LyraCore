use lyracore_shared::nav::{self, LegSearch, NavCellData};
use std::cell::RefCell;
use std::collections::HashMap;

const MAX_SEARCHES: usize = 32;
const MAX_CELLS: usize = 64;
const MIN_EXPANSIONS: u32 = 512;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Query {
    map: u32,
    coordinates: [u32; 5],
    budget: u32,
}

struct Search {
    cells: Vec<(u16, u16, Option<Vec<u8>>)>,
    result: LegSearch,
}

thread_local! {
    #[cfg(test)]
    static PLANNER_CALLS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    static SEARCHES: RefCell<HashMap<Query, Search>> = RefCell::default();
}

/// Only the grid planner is pure. Replay its reads in order, including absent cells,
/// to validate every walk mask and account for coverage before reusing its expansion count.
pub(super) fn plan(
    map: u32,
    fetch: &mut impl FnMut(u16, u16) -> Option<NavCellData>,
    from: (f32, f32),
    to: (f32, f32),
    stop: f32,
    budget: u32,
) -> LegSearch {
    let query = Query {
        map,
        coordinates: [from.0, from.1, to.0, to.1, stop].map(f32::to_bits),
        budget,
    };
    let hit = SEARCHES.with_borrow(|searches| {
        let search = searches.get(&query)?;
        search
            .cells
            .iter()
            .all(|(x, y, mask)| fetch(*x, *y).map(|cell| cell.walk) == *mask)
            .then(|| search.result.clone())
    });
    if let Some(result) = hit {
        return result;
    }

    let mut cells = Vec::new();
    #[cfg(test)]
    PLANNER_CALLS.set(PLANNER_CALLS.get() + 1);
    let result = nav::find_leg_in_range_ex(
        &mut |x, y| {
            let cell = fetch(x, y);
            if cells.len() <= MAX_CELLS {
                cells.push((x, y, cell.as_ref().map(|cell| cell.walk.clone())));
            }
            cell
        },
        from,
        to,
        stop,
        budget,
    );
    if result.expansions >= MIN_EXPANSIONS && cells.len() <= MAX_CELLS {
        SEARCHES.with_borrow_mut(|searches| {
            if searches.len() == MAX_SEARCHES {
                searches.clear();
            }
            searches.insert(
                query,
                Search {
                    cells,
                    result: result.clone(),
                },
            );
        });
    }
    result
}

#[test]
fn a_retried_search_charges_the_same_budget_and_rechecks_walkability() {
    let mut wall = |_, _| {
        let mut walk = vec![255; nav::WALK_BYTES];
        for y in 0..nav::WALK_DIM {
            nav::walk_set(&mut walk, 32, y, false);
        }
        Some(NavCellData {
            walk,
            obs: vec![],
            base_z: 0.0,
        })
    };
    let from = (10., 10.);
    let to = (20., 10.);
    SEARCHES.with_borrow_mut(HashMap::clear);
    PLANNER_CALLS.set(0);
    let first = plan(0, &mut wall, from, to, 0., MIN_EXPANSIONS);
    assert_eq!(first.expansions, MIN_EXPANSIONS);
    assert_eq!(plan(0, &mut wall, from, to, 0., MIN_EXPANSIONS), first);
    assert_eq!(
        PLANNER_CALLS.get(),
        1,
        "the identical retry must reuse the route"
    );
    assert_eq!(plan(0, &mut wall, from, to, 0., 1).expansions, 1);
    let open = plan(0, &mut |_, _| None, from, to, 0., MIN_EXPANSIONS);
    assert_eq!(open.outcome, nav::LegOutcome::Complete(vec![to]));
    assert_eq!(open.expansions, 0);
    assert_eq!(PLANNER_CALLS.get(), 3);
}
