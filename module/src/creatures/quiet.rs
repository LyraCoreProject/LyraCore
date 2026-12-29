//! Until when a pass has nothing to do for an idle creature, held between the rounds.
//!
//! A pass that finds nothing to do for a creature may note it, with the time when that ends. The note
//! must follow from that time and the rows that [`watch`] lists. A note never waits for anything
//! else: a creature that looks for units near it, follows a unit or belongs to a formation gets none.
//!
//! What wakes a creature early is always a write to one of those rows, also by a script, an operator
//! or a rollback, and [`watch`] is the one place that ends its notes. Writes from outside the Module
//! end all notes ([`start_over`]). Only the Native Host names the rows that change. Elsewhere there
//! are no notes. The conformance build runs the skipped work and fails if there was any.

use std::cell::RefCell;
use std::ops::Range;

use rustc_hash::FxHashMap;
use spacetimedb::{ReducerContext, Table};

#[derive(Clone, Copy)]
pub(crate) enum Pass {
    Patrol,
    Idle,
    EventAi,
}

/// For [`note`]: only a changed row ends it.
pub(crate) const UNTIL_CHANGED: u64 = u64::MAX;

#[derive(Default)]
struct Notes {
    watched: bool,
    /// By creature, for each [`Pass`]. The clock can step back, and a note says nothing about then.
    quiet_ms: FxHashMap<u64, [Range<u64>; 3]>,
}

thread_local! {
    static NOTES: RefCell<Notes> = RefCell::default();
}

pub(crate) fn note(guid: u64, pass: Pass, quiet_ms: Range<u64>) {
    NOTES.with_borrow_mut(|notes| {
        if notes.watched {
            notes.quiet_ms.entry(guid).or_default()[pass as usize] = quiet_ms;
        }
    });
}

pub(crate) fn has_nothing_to_do(guid: u64, pass: Pass, now_ms: u64) -> bool {
    NOTES.with_borrow(|notes| {
        let quiet_ms = notes.quiet_ms.get(&guid);
        quiet_ms.is_some_and(|quiet_ms| quiet_ms[pass as usize].contains(&now_ms))
    })
}

/// Runs work that a note skips, in the conformance build only, and fails if it writes a row.
#[cfg_attr(
    not(feature = "conformance_test_fixture"),
    allow(unused_variables, clippy::extra_unused_type_parameters)
)]
pub(crate) fn check_skipped<T>(what: &str, work: impl FnOnce() -> T) {
    #[cfg(all(feature = "conformance_test_fixture", not(target_arch = "wasm32")))]
    {
        let before = spacetimedb::native::writes();
        work();
        let writes = spacetimedb::native::writes() - before;
        if writes != 0 {
            spacetimedb::trap(&format!(
                "{what}: a creature with a note had {writes} rows to write"
            ));
        }
    }
}

/// The end of a leg or a stay that lasts at `now_ms`, on the clock of [`note`].
pub(crate) fn end_of_leg(now_ms: u64, leg_ends_ms: u32) -> u64 {
    now_ms + u64::from(leg_ends_ms.wrapping_sub(now_ms as u32))
}

/// For [`crate::outside_writes::lyracore_forget`] only.
pub(crate) fn start_over() {
    NOTES.take();
}

/// Names the rows that notes follow from. Run it before the first pass of a call.
pub(crate) fn watch(ctx: &ReducerContext) {
    use super::distraction::game_creature_distraction;
    use super::eventai::edges::game_creature_ai_returning_home;
    use super::eventai::movement::{game_creature_ai_movement_intent, game_creature_script_follow};
    use super::eventai::stored::game_creature_ai_script_policy;
    use super::eventai::tables::*;
    use super::tick::game_creature_spline;
    use crate::*;

    if NOTES.with_borrow(|notes| notes.watched) {
        return;
    }
    fn changed(guid: Option<u64>) {
        NOTES.with_borrow_mut(|notes| match guid {
            Some(guid) => drop(notes.quiet_ms.remove(&guid)),
            None => notes.quiet_ms.clear(),
        });
    }
    let db = &ctx.db;
    let watched = [
        db.game_world_entity()
            .on_change(|row| changed(row.map(|row| row.guid))),
        db.game_creature_spline()
            .on_change(|row| changed(row.map(|row| row.guid))),
        db.game_creature_ai_state()
            .on_change(|row| changed(row.map(|row| row.creature_guid))),
        db.game_creature_ai_rule_state()
            .on_change(|row| changed(row.map(|row| row.creature_guid))),
        db.game_creature_ai_movement_intent()
            .on_change(|row| changed(row.map(|row| row.creature_guid))),
        db.game_creature_ai_returning_home()
            .on_change(|row| changed(row.map(|row| row.creature_guid))),
        db.game_creature_script_follow()
            .on_change(|row| changed(row.map(|row| row.creature_guid))),
        db.game_creature_distraction()
            .on_change(|row| changed(row.map(|row| row.creature_guid))),
        // Content. A write names no row and ends all notes.
        db.game_creature_spawn()
            .on_change(|row| changed(row.map(|row| row.guid))),
        db.game_creature_waypoint()
            .on_change(|row| changed(row.map(|row| row.creature_guid))),
        db.game_creature_ai_definition()
            .on_change(|_| changed(None)),
        db.game_creature_ai_script_policy()
            .on_change(|_| changed(None)),
    ];
    NOTES.with_borrow_mut(|notes| notes.watched = watched.into_iter().all(|named| named));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_note_holds_for_its_time_and_its_pass() {
        note(7, Pass::Patrol, 100..200);
        assert!(!has_nothing_to_do(7, Pass::Patrol, 150), "nobody watches");
        NOTES.with_borrow_mut(|notes| notes.watched = true);
        note(7, Pass::Patrol, 100..200);
        let at = |pass, now| has_nothing_to_do(7, pass, now);
        assert!(at(Pass::Patrol, 100) && at(Pass::Patrol, 199));
        assert!(!at(Pass::Patrol, 99) && !at(Pass::Patrol, 200));
        assert!(!at(Pass::Idle, 150));
        start_over();
        assert!(!at(Pass::Patrol, 150));
    }
}
