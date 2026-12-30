use std::cell::Cell;

use lyracore_shared::{spatial, terrain::cell_index};
use spacetimedb::ReducerContext;

use super::WorldEntity;

/// The value a placement writes to `last_move_ms`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MoveClock {
    At(u32),
    Unchanged,
}

impl MoveClock {
    /// Native World Sessions supply client time, and a possessor's client the time of the unit it
    /// possesses; bots and other creatures use the Realm Clock.
    pub(crate) fn realm(ctx: &ReducerContext, mover: &WorldEntity, now_ms: u32) -> Self {
        let possessed = mover.unit_flags & lyracore_shared::constants::unit_flags::POSSESSED != 0;
        if possessed || (mover.is_player() && crate::native::has_world_session(ctx, mover.guid)) {
            Self::Unchanged
        } else {
            Self::At(now_ms)
        }
    }
}

/// Whether a placement moved the entity into another cell; `explore` applies the consequences.
#[must_use = "explore the entered cell, or call `unexplored` to name why not"]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CellCrossing(bool);

/// The cells of sleeping patrols, outside every map. Leaders have their own, so that one index range
/// lists them.
pub(crate) const SLEEPING_LEADER: i64 = i64::MIN;
pub(crate) const SLEEPING_FOLLOWER: i64 = i64::MIN + 1;

thread_local! {
    static ONLY_THE_PLACE: Cell<bool> = const { Cell::new(false) };
}

/// For a watcher of the unit rows: whether this write changes only what [`WorldEntity::placed_like`] lists.
pub(crate) fn writes_only_the_place() -> bool {
    ONLY_THE_PLACE.get()
}

pub(super) fn write_only_the_place<T>(write: impl FnOnce() -> T) -> T {
    struct End;
    impl Drop for End {
        fn drop(&mut self) {
            ONLY_THE_PLACE.set(false);
        }
    }
    ONLY_THE_PLACE.set(true);
    let _end = End;
    write()
}

impl WorldEntity {
    /// The unit with every field that a move alone can change taken from `moved`.
    pub(super) fn placed_like(self, moved: &Self) -> Self {
        Self {
            x: moved.x,
            y: moved.y,
            z: moved.z,
            orientation: moved.orientation,
            grid_x: moved.grid_x,
            grid_y: moved.grid_y,
            cell: moved.cell,
            movement_flags: moved.movement_flags,
            last_move_ms: moved.last_move_ms,
            movement_received_micros: moved.movement_received_micros,
            ..self
        }
    }

    /// Whether the unit is part of a sleeping patrol, which only its timetable places.
    pub(crate) fn sleeps(&self) -> bool {
        self.cell <= SLEEPING_FOLLOWER
    }

    /// Takes the unit out of its cell, so that no reader that goes by cell finds it at its old place.
    pub(crate) fn sleep_in(&mut self, cell: i64) {
        self.cell = cell;
    }

    pub(crate) fn place(&mut self, x: f32, y: f32, z: f32, clock: MoveClock) -> CellCrossing {
        // Terrain cells are smaller than the visibility grid and have different boundaries.
        let terrain_changed = self.is_player()
            && (cell_index(self.x) != cell_index(x) || cell_index(self.y) != cell_index(y));
        let previous_grid = (self.grid_x, self.grid_y);
        let (grid_x, grid_y) = spatial::grid_cell(x, y);
        self.x = x;
        self.y = y;
        self.z = z;
        self.grid_x = grid_x;
        self.grid_y = grid_y;
        self.cell = spatial::grid_cell_id(grid_x, grid_y);
        if let MoveClock::At(ms) = clock {
            self.last_move_ms = ms;
        }
        CellCrossing(terrain_changed || (grid_x, grid_y) != previous_grid)
    }

    pub(crate) fn turn(&mut self, orientation: f32) {
        self.orientation = orientation;
    }
}

impl CellCrossing {
    pub(super) fn changed(self) -> bool {
        self.0
    }

    /// Ghosts change zones, but only living Characters discover areas.
    pub(crate) fn explore(
        self,
        ctx: &ReducerContext,
        entity: &mut WorldEntity,
        relocated: bool,
    ) -> Option<std::rc::Rc<crate::GameArea>> {
        // Player::SetPosition checks discovery on a position change even if
        // the first move after login stays inside the same terrain cell.
        if !(relocated || self.changed()) || !entity.is_player() || entity.is_flying() {
            return None;
        }
        let area =
            crate::terrain::area_at_height(ctx, entity.map_id, entity.x, entity.y, entity.z)?;
        if !entity.dead {
            crate::exploration::check_area_exploration(ctx, entity, &area);
        }
        // A Character can change floors without leaving the horizontal cell.
        entity.zone_id = crate::terrain::zone_of(&area);
        Some(area)
    }

    pub(crate) fn unexplored(self) {}
}

#[cfg(test)]
mod tests {
    use super::{CellCrossing, MoveClock};
    use lyracore_shared::spatial;

    fn entity_at(x: f32) -> crate::WorldEntity {
        let (grid_x, grid_y) = spatial::grid_cell(x, 0.0);
        let mut entity = crate::helpers::tests::entity(7, 0, 0, grid_x, grid_y);
        entity.x = x;
        entity.cell = spatial::grid_cell_id(grid_x, grid_y);
        entity
    }

    #[test]
    fn a_placement_past_a_cell_edge_moves_the_grid_address_and_reports_the_crossing() {
        let mut entity = entity_at(15.0);
        let before = entity.cell;
        assert_eq!(
            entity.place(20.0, 0.0, 1.0, MoveClock::Unchanged),
            CellCrossing(true)
        );
        assert_ne!(entity.cell, before);
        assert_eq!(
            entity.cell,
            spatial::grid_cell_id(entity.grid_x, entity.grid_y)
        );
        assert_eq!((entity.x, entity.y, entity.z), (20.0, 0.0, 1.0));
        assert_eq!(
            entity.place(21.0, 0.0, 1.0, MoveClock::Unchanged),
            CellCrossing(false)
        );
    }

    #[test]
    fn a_placement_writes_the_move_clock_only_when_given_one() {
        let mut entity = entity_at(15.0);
        entity.last_move_ms = 100;
        entity
            .place(16.0, 0.0, 0.0, MoveClock::Unchanged)
            .unexplored();
        assert_eq!(entity.last_move_ms, 100);
        entity
            .place(16.0, 0.0, 0.0, MoveClock::At(250))
            .unexplored();
        assert_eq!(entity.last_move_ms, 250);
    }
}
