//! How many Auras each unit has, and how they hide it, held between calls. Most creatures have none,
//! and each pass asks.

use std::cell::RefCell;

use rustc_hash::FxHashMap;
use spacetimedb::{ReducerContext, Table};

use crate::outside_writes::Watched;
use crate::{game_aura, Aura};

#[derive(Default)]
struct Bearers {
    watched: Watched,
    /// `None` until the next question. Units without Auras are not in it.
    auras: Option<FxHashMap<u64, u32>>,
    /// [`concealment`] of the units that a pass asked for since their last change.
    concealment: FxHashMap<u64, Concealment>,
}

/// The change of the range at which others detect the unit, and its stealth.
type Concealment = (f32, Option<i32>);

thread_local! {
    static BEARERS: RefCell<Bearers> = RefCell::default();
}

impl Bearers {
    fn start_over(&mut self) {
        self.auras = None;
        self.concealment.clear();
    }

    fn write(&mut self, before: Option<u64>, after: Option<u64>) {
        let Some(auras) = self.auras.as_mut().filter(|_| before != after) else {
            return;
        };
        if let Some(unit) = after {
            *auras.entry(unit).or_default() += 1;
        }
        if let Some(unit) = before {
            let left = auras.get(&unit).map_or(0, |count| count - 1);
            if left == 0 {
                auras.remove(&unit);
            } else {
                auras.insert(unit, left);
            }
        }
    }
}

fn written(before: Option<&Aura>, after: Option<&Aura>) {
    let unit = |aura: &Aura| aura.target_guid;
    let (before, after) = (before.map(unit), after.map(unit));
    BEARERS.with_borrow_mut(|held| {
        // An undone call names no row.
        if before.is_none() && after.is_none() {
            return held.start_over();
        }
        for unit in before.into_iter().chain(after) {
            held.concealment.remove(&unit);
        }
        held.write(before, after);
    });
}

/// Whether the unit is known to have no Aura. `false` where the Module cannot know of every write.
pub(super) fn has_none(ctx: &ReducerContext, unit: u64) -> bool {
    BEARERS.with_borrow_mut(|held| {
        let table = ctx.db.game_aura();
        if held.watched.register(|| table.on_write(written)) {
            held.start_over();
        }
        if !held.watched.holds() {
            return false;
        }
        let read = || {
            let mut auras = FxHashMap::default();
            for aura in table.iter().shared() {
                *auras.entry(aura.target_guid).or_default() += 1;
            }
            auras
        };
        !held.auras.get_or_insert_with(read).contains_key(&unit)
    })
}

pub(crate) fn concealment(ctx: &ReducerContext, unit: u64) -> Concealment {
    let read = || crate::modifiers::concealment(crate::modifiers::aura_amounts(ctx, unit));
    let known = BEARERS.with_borrow(|held| {
        let concealment = held.concealment.get(&unit);
        concealment.copied().filter(|_| held.watched.holds())
    });
    if let Some(held) = known {
        super::audit("how Auras hide a unit", || held, read);
        return held;
    }
    if has_none(ctx, unit) {
        return Concealment::default();
    }
    let concealment = read();
    BEARERS.with_borrow_mut(|held| {
        if held.watched.holds() {
            held.concealment.insert(unit, concealment);
        }
    });
    concealment
}

/// For [`crate::outside_writes::lyracore_forget`] only.
pub(crate) fn start_over() {
    BEARERS.with_borrow_mut(Bearers::start_over);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_unit_has_none_again_when_its_last_aura_goes() {
        let mut held = Bearers {
            auras: Some(FxHashMap::default()),
            ..Bearers::default()
        };
        let units = |held: &Bearers| {
            let mut units: Vec<_> = held.auras.iter().flatten().map(|(&u, &n)| (u, n)).collect();
            units.sort_unstable();
            units
        };
        held.write(None, Some(7));
        held.write(None, Some(7));
        held.write(Some(7), Some(7));
        held.write(Some(7), Some(8));
        assert_eq!(units(&held), [(7, 1), (8, 1)]);
        held.write(Some(7), None);
        assert_eq!(units(&held), [(8, 1)]);
    }

    #[test]
    fn an_undone_call_ends_all_that_is_held() {
        BEARERS.with_borrow_mut(|held| {
            held.auras = Some(FxHashMap::from_iter([(7, 1)]));
            held.concealment.insert(7, (2., None));
        });
        written(None, None);
        BEARERS.with_borrow(|held| assert!(held.auras.is_none() && held.concealment.is_empty()));
    }
}
