use std::cell::Cell;

use spacetimedb::ReducerContext;

use super::WorldEntity;
use crate::creatures::tick::{game_creature_spline, CreatureSpline};

/// Where a unit is: a point and a heading in radians.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct Position {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub orientation: f32,
}

thread_local! {
    // Unit::SetInFront turns the unit until its next spline update. Only cast
    // checks and target selection need this synchronous view of the current leg.
    static CAST_TURN: Cell<Option<(u64, u32)>> = const { Cell::new(None) };
}

impl Position {
    pub(crate) fn for_cast(ctx: &ReducerContext, unit: &WorldEntity) -> Self {
        let leg = ctx.db.game_creature_spline().guid().find(unit.guid);
        let mut at = position_on_leg(unit, leg.as_ref(), crate::time::now_micros(ctx));
        if let Some(row) = moving_leg(unit, leg.as_ref()) {
            if CAST_TURN.get() == Some((unit.guid, row.spline_id)) {
                at.orientation = unit.orientation;
            }
        }
        at
    }

    /// Preserve the leg and its time base. Nested casts restore the outer turn
    /// on every return. A replacement leg immediately uses its own tangent.
    pub(crate) fn with_cast_turn<R>(
        ctx: &ReducerContext,
        mut unit: WorldEntity,
        angle: f32,
        cast: impl FnOnce(WorldEntity) -> R,
    ) -> R {
        struct Restore(Option<(u64, u32)>);
        impl Drop for Restore {
            fn drop(&mut self) {
                CAST_TURN.set(self.0);
            }
        }
        let leg = ctx.db.game_creature_spline().guid().find(unit.guid);
        let _restore = moving_leg(&unit, leg.as_ref())
            .map(|row| Restore(CAST_TURN.replace(Some((unit.guid, row.spline_id)))));
        if unit.orientation != angle {
            unit.turn(angle);
            unit = unit.update(ctx);
        }
        cast(unit)
    }

    /// Both live and predictive sampling fall back only for an absent or
    /// invalid projection. An elapsed leg can still supply its endpoint.
    pub(crate) fn projected(unit: &WorldEntity, sample: Option<Self>) -> Self {
        sample
            .filter(|p| p.x.is_finite() && p.y.is_finite() && p.z.is_finite())
            .unwrap_or_else(|| Position::stored(unit))
    }

    /// The unit's stored position, which is where it is when it is not on a leg.
    pub(crate) fn stored(unit: &WorldEntity) -> Self {
        Self {
            x: unit.x,
            y: unit.y,
            z: unit.z,
            orientation: unit.orientation,
        }
    }

    pub(crate) fn point(&self) -> (f32, f32, f32) {
        (self.x, self.y, self.z)
    }

    /// The `[x, y, z, orientation]` a teleport or a spawn takes.
    pub(crate) fn pose(&self) -> [f32; 4] {
        [self.x, self.y, self.z, self.orientation]
    }

    pub(crate) fn dist_sq(&self, other: &Position) -> f32 {
        let (dx, dy, dz) = (other.x - self.x, other.y - self.y, other.z - self.z);
        dx * dx + dy * dy + dz * dz
    }

    pub(crate) fn dist_2d_sq(&self, other: &Position) -> f32 {
        let (dx, dy) = (other.x - self.x, other.y - self.y);
        dx * dx + dy * dy
    }
}

/// Where `unit` is at the transaction's time: its Leg Position on a leg, its timetable's place as a
/// sleeping patrol, else its stored position.
/// One primary-key seek on `game_creature_spline`.
pub(crate) fn position(ctx: &ReducerContext, unit: &WorldEntity) -> Position {
    if unit.sleeps() {
        return crate::creatures::patrol_sleep::sleeping_position(ctx, unit);
    }
    let leg = ctx.db.game_creature_spline().guid().find(unit.guid);
    position_on_leg(unit, leg.as_ref(), crate::time::now_micros(ctx))
}

/// The squared 3D distance between where `a` and `b` are: two seeks.
pub(crate) fn distance_sq(ctx: &ReducerContext, a: &WorldEntity, b: &WorldEntity) -> f32 {
    position(ctx, a).dist_sq(&position(ctx, b))
}

/// Whether `unit`'s leg row still moves it at `now_micros`; a landed leg does not.
pub(crate) fn leg_in_flight(
    unit: &WorldEntity,
    leg: Option<&CreatureSpline>,
    now_micros: u64,
) -> bool {
    moving_leg(unit, leg).is_some_and(|leg| {
        leg.start_micros
            .saturating_add(u64::from(leg.dur_ms) * 1000)
            > now_micros
    })
}

/// `leg` when it moves `unit`: a zero-length leg (a halt, a park or a facing) stands at the stored
/// position, and a leg in another partition is stale.
pub(crate) fn moving_leg<'a>(
    unit: &WorldEntity,
    leg: Option<&'a CreatureSpline>,
) -> Option<&'a CreatureSpline> {
    leg.filter(|leg| {
        leg.dur_ms > 0 && leg.map_id == unit.map_id && leg.instance_id == unit.instance_id
    })
}

/// `unit`'s position at `now_micros` when the caller already read its leg row.
pub(crate) fn position_on_leg(
    unit: &WorldEntity,
    leg: Option<&CreatureSpline>,
    now_micros: u64,
) -> Position {
    Position::projected(
        unit,
        moving_leg(unit, leg)
            .map(|leg| crate::creatures::cycle::leg_position(unit, leg, now_micros)),
    )
}
