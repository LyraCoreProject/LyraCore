//! Awake creatures that idle movement can skip: `docs/adr/0014-run-creatures-when-due.md` §2.

use std::collections::HashSet;

use spacetimedb::{table, ReducerContext};

use super::cadence::TickSlice;
use crate::WorldEntity;

/// Idle movement has nothing to do for the creature before `until_ms`. No row means visit it.
#[table(
    accessor = game_creature_idle_wait,
    name = "volatile_game_creature_idle_wait",
    index(accessor = by_slice_until, btree(columns = [slice, until_ms]))
)]
pub struct CreatureIdleWait {
    #[primary_key]
    pub creature_guid: u64,
    pub slice: u32,
    pub until_ms: u64,
}

crate::outside_table_catalog!(game_creature_idle_wait);

pub(crate) fn waiting(ctx: &ReducerContext, slice: TickSlice, now_ms: u64) -> HashSet<u64> {
    ctx.db
        .game_creature_idle_wait()
        .by_slice_until()
        .filter((slice.index, (now_ms + 1)..))
        .map(|row| row.creature_guid)
        .collect()
}

pub(crate) fn wait(ctx: &ReducerContext, creature_guid: u64, until_ms: u64) {
    ctx.db
        .game_creature_idle_wait()
        .creature_guid()
        .insert_or_update(CreatureIdleWait {
            creature_guid,
            slice: TickSlice::index_for(creature_guid),
            until_ms,
        });
}

/// Call after a change that can give an idle creature something to do.
pub(crate) fn wake(ctx: &ReducerContext, creature_guid: u64) {
    ctx.db
        .game_creature_idle_wait()
        .creature_guid()
        .delete(creature_guid);
}

/// The unit columns that idle movement decides on. A pose alone does not count: a creature
/// that crosses a cell mid-leg still has nothing to do.
pub(crate) fn changes_idle_movement(old: &WorldEntity, new: &WorldEntity) -> bool {
    let of = |unit: &WorldEntity| {
        (
            unit.entry,
            unit.map_id,
            unit.instance_id,
            unit.leg_ends_ms,
            unit.wp_target,
        )
    };
    !new.is_player() && of(old) != of(new)
}

#[test]
fn a_new_leg_wakes_a_waiting_creature_and_a_cell_crossing_does_not() {
    let old = WorldEntity::blank(lyracore_shared::guid::creature(1, 7), 0, 0, [0.; 4]);
    let mut moved = old.clone();
    moved.x += 100.0;
    moved.cell += 1;
    assert!(!changes_idle_movement(&old, &moved));
    moved.leg_ends_ms += 1;
    assert!(changes_idle_movement(&old, &moved));
}
