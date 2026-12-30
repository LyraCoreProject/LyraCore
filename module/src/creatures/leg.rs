#![expect(
    clippy::disallowed_fields,
    reason = "the leg writer moves its mover's stored position to where each leg starts"
)]

use spacetimedb::ReducerContext;

use super::tick::{game_creature_spline, CreaturePath, CreaturePathPoint};
use crate::world::MoveClock;
use crate::{game_world_entity, CreatureSpline, WorldEntity};

const SCRIPT_ROUTE_QUERIES: usize = 16;

pub(crate) struct Course {
    to: (f32, f32, f32),
    duration_ms: u32,
    run: bool,
    path: Option<CreaturePath>,
    back_off_from: u64,
    inform_point: Option<u32>,
    flying: bool,
    ignore_ground: bool,
    scripted_point: bool,
    pub(crate) charge_victim: u64,
    held_until_landed: bool,
    final_facing: Option<f32>,
}

impl Course {
    pub(crate) fn straight(to: (f32, f32, f32), duration_ms: u32, run: bool) -> Self {
        Course {
            to,
            duration_ms,
            run,
            path: None,
            back_off_from: 0,
            inform_point: None,
            flying: false,
            ignore_ground: false,
            scripted_point: false,
            charge_victim: 0,
            held_until_landed: false,
            final_facing: None,
        }
    }

    /// A straight course whose destination snaps to the ground below `to`, or `z_fallback`.
    pub(crate) fn on_ground(
        ctx: &ReducerContext,
        mover: &WorldEntity,
        to: (f32, f32),
        z_fallback: f32,
        duration_ms: u32,
        run: bool,
    ) -> Self {
        if super::alterac_troops::rider(mover) {
            return Self::straight((to.0, to.1, z_fallback), duration_ms, true);
        }
        let z = height_at(ctx, mover, to, z_fallback);
        Self::straight((to.0, to.1, z), duration_ms, run)
    }

    /// Stamps `leg_ends_ms`, so the creature's idle passes leave the leg alone until it lands.
    pub(crate) fn held_until_landed(mut self, held: bool) -> Self {
        self.held_until_landed = held;
        self
    }

    pub(super) fn flying(mut self, flying: bool) -> Self {
        self.flying = flying;
        self
    }

    pub(super) fn authored_path(mut self) -> Self {
        self.ignore_ground = true;
        self
    }

    pub(crate) fn final_facing(mut self, angle: Option<f32>) -> Self {
        self.final_facing = angle;
        self
    }

    pub(super) fn inform_on_landing(mut self, point: u32) -> Self {
        self.inform_point = Some(point);
        self
    }

    pub(crate) fn backing_off_from(mut self, victim: u64) -> Self {
        self.back_off_from = victim;
        self
    }
}

/// The height at which the mover stands or swims at `to`, near `z_fallback`.
pub(super) fn height_at(
    ctx: &ReducerContext,
    mover: &WorldEntity,
    to: (f32, f32),
    z_fallback: f32,
) -> f32 {
    if mover.movement_flags & lyracore_shared::movement_flags::ON_TRANSPORT != 0 {
        return z_fallback;
    }
    let z = crate::terrain::snap_z(ctx, mover.map_id, mover.instance_id, to.0, to.1, z_fallback);
    if mover.unit_flags & 0x8000 != 0 && super::habitat::swims(super::habitat::of(ctx, mover)) {
        if let Some(surface) = crate::terrain::liquid_level_at(ctx, mover.map_id, to.0, to.1)
            .filter(|&level| crate::terrain::swimmable(z, level, None))
        {
            return z_fallback.clamp(z, surface);
        }
    }
    z
}

/// Sends the mover on `course` from where the client draws it and writes the mover, unless the
/// mover is a creature that replaces a leg in flight and only its pose and move time change, in its
/// stored cell.
pub(crate) fn start(ctx: &ReducerContext, mut mover: WorldEntity, course: Course) {
    let previous = CreatureSpline::find(ctx, mover.guid);
    let replans = !mover.is_player()
        && crate::world::leg_in_flight(&mover, previous.as_deref(), crate::time::now_micros(ctx));
    if !begin_over(ctx, &mut mover, course, previous) {
        return;
    }
    let unchanged = replans
        && crate::pass::unit(ctx, mover.guid)
            .is_some_and(|stored| only_drawn_pose_changed((*stored).clone(), &mover));
    if !unchanged {
        mover.update(ctx);
    }
}

/// Whether `moved` differs from `stored` only in its pose (`x`, `y`, `z`, `orientation`) and its
/// move time, in the same cell. The new leg draws that pose and its heading. The move time stays
/// stale until the leg is stored again: at a cell entry or a landing, or by a stop or a halt that
/// ends it, each of which stamps the time it stopped moving.
fn only_drawn_pose_changed(mut stored: WorldEntity, moved: &WorldEntity) -> bool {
    stored.x = moved.x;
    stored.y = moved.y;
    stored.z = moved.z;
    stored.orientation = moved.orientation;
    stored.last_move_ms = moved.last_move_ms;
    stored == *moved
}

/// Sends the mover on `course` from where the client draws it, which becomes its stored position;
/// the caller writes the mover. A course with a non-finite destination is refused: false, and the
/// mover is unchanged.
pub(crate) fn begin(ctx: &ReducerContext, mover: &mut WorldEntity, course: Course) -> bool {
    let previous = CreatureSpline::find(ctx, mover.guid);
    begin_over(ctx, mover, course, previous)
}

// One snapshot gives the rendered origin, next spline id and insert/update decision.
fn begin_over(
    ctx: &ReducerContext,
    mover: &mut WorldEntity,
    course: Course,
    previous: Option<std::rc::Rc<CreatureSpline>>,
) -> bool {
    let (x, y, z) = course.to;
    if !super::ai::finite_point(x, y, z) {
        spacetimedb::log::error!(
            "refused a non-finite leg for guid {} -> ({x}, {y}, {z}); the creature stays at its \
             last good position",
            mover.guid
        );
        return false;
    }
    let previous_id = previous.as_ref().map(|leg| leg.spline_id);
    if let Some(leg) = &previous {
        place_on_leg(ctx, mover, leg);
    }
    let now_ms = crate::time::now_ms_u32(ctx);
    // MoveSplineInit::Launch keeps this gait after the spline finishes.
    if !mover.is_player() {
        crate::spell::charm::set_walk(&mut mover.movement_flags, !course.run);
    }
    let facing_point = course
        .path
        .as_ref()
        .and_then(|path| path.points.first())
        .map_or((x, y), |point| (point.x, point.y));
    CreatureSpline {
        run: course.run,
        flying: course.flying || super::alterac_troops::rider(mover),
        ignore_ground: course.ignore_ground || super::alterac_troops::rider(mover),
        facing: course.final_facing.is_some(),
        facing_angle: course.final_facing.unwrap_or_default(),
        walk_speed: if !course.run
            && course
                .path
                .as_ref()
                .is_some_and(|path| path.points.len() > 1)
        {
            crate::modifiers::creature_walk_speed(ctx, mover)
        } else {
            lyracore_shared::constants::speeds::WALK
        },
        path: course.path,
        back_off_from: course.back_off_from,
        inform_point: course.inform_point,
        scripted_point: course.scripted_point,
        charge_victim: course.charge_victim,
        ..Origin::of(mover).row(ctx, course.to, course.duration_ms.max(1), previous_id)
    }
    .store(ctx, previous_id.is_some());
    // A normal spline leaves the client facing along the leg.
    if facing_point != (mover.x, mover.y) {
        mover.orientation = (facing_point.1 - mover.y).atan2(facing_point.0 - mover.x);
    }
    if let MoveClock::At(ms) = MoveClock::realm(ctx, mover, now_ms) {
        mover.last_move_ms = ms;
    }
    if course.held_until_landed {
        mover.leg_ends_ms = now_ms.wrapping_add(course.duration_ms);
    }
    true
}

#[cfg(feature = "conformance_test_fixture")]
pub(crate) fn stage_raw_path(
    ctx: &ReducerContext,
    mut mover: WorldEntity,
    points: Vec<CreaturePathPoint>,
    run: bool,
    dur_ms: u32,
    elapsed_ms: u32,
) -> Result<(), String> {
    if points.len() > SCRIPT_ROUTE_QUERIES * lyracore_shared::movement_path::MAX_POINTS
        || points
            .iter()
            .any(|p| !super::ai::finite_point(p.x, p.y, p.z))
    {
        return Err("invalid creature spline points".into());
    }
    let end = points.last().ok_or("empty creature spline")?;
    if elapsed_ms >= dur_ms {
        return Err("expected an active creature spline".into());
    }
    let previous = CreatureSpline::find(ctx, mover.guid);
    let mut row = Origin::of(&mover).row(
        ctx,
        (end.x, end.y, end.z),
        dur_ms,
        previous.as_ref().map(|s| s.spline_id),
    );
    row.start_micros = row
        .start_micros
        .checked_sub(u64::from(elapsed_ms) * 1000)
        .ok_or("creature spline predates the realm clock")?;
    row.path = Some(CreaturePath {
        points,
        navigation: crate::nav::inputs(ctx, mover.map_id),
    });
    row.run = run;
    if !run {
        row.walk_speed = crate::modifiers::creature_walk_speed(ctx, &mover);
    }
    row.store(ctx, previous.is_some());
    crate::spell::charm::set_walk(&mut mover.movement_flags, !run);
    mover.leg_ends_ms = crate::time::now_ms_u32(ctx).wrapping_add(dur_ms - elapsed_ms);
    mover.update(ctx);
    Ok(())
}

/// Sends the mover along a Route Path from where the client draws it and writes the mover.
#[cfg_attr(not(has_packages), allow(dead_code))]
pub(crate) fn start_path(
    ctx: &ReducerContext,
    mut mover: WorldEntity,
    points: Vec<(f32, f32, f32)>,
    run: bool,
) {
    use lyracore_shared::movement_path;
    if points.is_empty() {
        return;
    }
    place_where_rendered(ctx, &mut mover);
    let length = movement_path::length((mover.x, mover.y, mover.z), &points);
    if !length.is_finite() {
        return;
    }
    if length <= 0.0 {
        stop(ctx, &mut mover);
        mover.update(ctx);
        return;
    }
    let speed = if run {
        crate::modifiers::creature_run_speed(ctx, &mover)
    } else {
        crate::modifiers::creature_walk_speed(ctx, &mover)
    };
    let duration_ms = (length / speed * 1000.0).ceil().max(1.0) as u32;
    let course = path_course(ctx, mover.map_id, &points, duration_ms, run);
    start(ctx, mover, course);
}

/// Sends a living creature on one straight leg from where the client draws it to `(x, y, z)`.
pub(crate) fn move_to_point(
    ctx: &ReducerContext,
    creature_guid: u64,
    x: f32,
    y: f32,
    z: f32,
    run: bool,
) -> Result<(), String> {
    if let Some(PointMover {
        mut mover,
        speed,
        flat,
    }) = point_mover(ctx, creature_guid, (x, y), run)?
    {
        if flat <= f32::EPSILON {
            stop(ctx, &mut mover);
            mover.update(ctx);
            return Ok(());
        }
        let duration_ms = ((flat / speed) * 1000.0) as u32;
        let mut course = Course::straight((x, y, z), duration_ms, run);
        course.scripted_point = true;
        start(ctx, mover, course);
    }
    Ok(())
}

struct PointMover {
    mover: WorldEntity,
    speed: f32,
    /// The distance to the point on the map plane.
    flat: f32,
}

/// The creature a point move sends, placed where drawn; `None` if it cannot move.
fn point_mover(
    ctx: &ReducerContext,
    creature_guid: u64,
    (x, y): (f32, f32),
    run: bool,
) -> Result<Option<PointMover>, String> {
    let Some(mut mover) = ctx.db.game_world_entity().guid().find(creature_guid) else {
        return Err(format!("no live entity {creature_guid}"));
    };
    if mover.is_player() {
        return Err("move_to_point targets creatures only".to_string());
    }
    if mover.dead {
        return Err("mover is dead".to_string());
    }
    let base = if run {
        crate::modifiers::creature_run_speed(ctx, &mover)
    } else {
        crate::modifiers::creature_walk_speed(ctx, &mover)
    };
    let speed = if run {
        crate::modifiers::effective_move_speed(ctx, creature_guid, base)
    } else {
        base
    };
    if speed <= 0.0 {
        return Ok(None);
    }
    place_where_rendered(ctx, &mut mover);
    let flat = (x - mover.x).hypot(y - mover.y);
    Ok(Some(PointMover { mover, speed, flat }))
}

/// A script's move, vmangos `Map::ScriptCommand_MoveTo`; idle passes leave its leg alone.
pub(crate) struct ScriptedMove {
    pub to: (f32, f32, f32),
    pub run: bool,
    /// How long the straight distance takes; 0 moves at the mover's own speed.
    pub travel_ms: u32,
    /// vmangos MOVE_PATHFINDING: follow the Route Path where navigation finds one to the point.
    pub pathfinding: bool,
    pub inform_point: Option<u32>,
}

impl ScriptedMove {
    pub(crate) fn start(&self, ctx: &ReducerContext, creature_guid: u64) -> Result<(), String> {
        self.start_facing(ctx, creature_guid, None)
    }

    pub(crate) fn fly(&self, ctx: &ReducerContext, creature_guid: u64) -> Result<(), String> {
        if let Some(mut unit) = ctx.db.game_world_entity().guid().find(creature_guid) {
            super::presentation::set_fly(&mut unit, true);
            unit.update(ctx);
        }
        self.start_with_options(ctx, creature_guid, None, 0x08 | 0x40)
    }

    pub(crate) fn start_facing(
        &self,
        ctx: &ReducerContext,
        creature_guid: u64,
        facing: Option<f32>,
    ) -> Result<(), String> {
        // Other scripted callers historically requested an exact destination.
        self.start_with_options(ctx, creature_guid, facing, 0x40)
    }

    pub(super) fn start_with_options(
        &self,
        ctx: &ReducerContext,
        creature_guid: u64,
        facing: Option<f32>,
        options: u32,
    ) -> Result<(), String> {
        // Encounter code can supply travel_ms calculated from a desired
        // centre-to-centre speed. Only SQL MoveTo uses GetDistance.
        self.start_with_radius(ctx, creature_guid, facing, options, 0.0)
    }

    pub(super) fn start_with_radius(
        &self,
        ctx: &ReducerContext,
        creature_guid: u64,
        facing: Option<f32>,
        options: u32,
        radius: f32,
    ) -> Result<(), String> {
        use lyracore_shared::movement_path;
        let (x, y, z) = self.to;
        let Some(PointMover { mover, speed, flat }) =
            point_mover(ctx, creature_guid, (x, y), self.run)?
        else {
            return Ok(());
        };
        if self.pathfinding
            && options & (0x08 | 0x40) == 0
            && !super::habitat::accessible(
                ctx,
                mover.map_id,
                super::habitat::of(ctx, &mover),
                x,
                y,
                Some(z),
            )
        {
            return Ok(());
        }
        let from = (mover.x, mover.y, mover.z);
        // ScriptCommand_MoveTo derives speed from the distance to the
        // surface, but MoveSpline times the entire centre path.
        let distance = (movement_path::distance(from, self.to) - radius).max(0.0);
        let route = (self.pathfinding && flat > f32::EPSILON)
            .then(|| route_to(ctx, &mover, self.to, options))
            .flatten();
        // vmangos turns the travel time into a speed, so a path longer than the line takes longer.
        let duration_ms = scripted_duration_ms(
            self.travel_ms,
            speed,
            distance,
            from,
            route.as_deref().unwrap_or(std::slice::from_ref(&self.to)),
        );
        let mut course = match route {
            Some(points) => path_course(ctx, mover.map_id, &points, duration_ms, self.run),
            None => Course::straight(self.to, duration_ms, self.run),
        };
        course.flying = options & 0x08 != 0;
        course.ignore_ground = options & 0x40 != 0;
        course.inform_point = self.inform_point;
        course.scripted_point = true;
        start(
            ctx,
            mover,
            course.final_facing(facing).held_until_landed(true),
        );
        Ok(())
    }
}

pub(crate) fn path_course(
    ctx: &ReducerContext,
    map_id: u32,
    points: &[(f32, f32, f32)],
    duration_ms: u32,
    run: bool,
) -> Course {
    Course {
        path: Some(CreaturePath {
            navigation: crate::nav::inputs(ctx, map_id),
            points: points
                .iter()
                .map(|&(x, y, z)| CreaturePathPoint { x, y, z })
                .collect(),
        }),
        ..Course::straight(
            *points.last().expect("route reaches destination"),
            duration_ms,
            run,
        )
    }
}

/// vmangos GetNearPoint with zero searcher radius. Distance is measured from the
/// target's edge, on the ray through the mover, even when the two start together.
pub(super) fn distancing_point(from: (f32, f32), target: (f32, f32), radius: f32) -> (f32, f32) {
    let (dx, dy) = (from.0 - target.0, from.1 - target.1);
    let len = dx.hypot(dy);
    let (ux, uy) = if len > 0.0 {
        (dx / len, dy / len)
    } else {
        (1.0, 0.0)
    };
    (target.0 + ux * radius, target.1 + uy * radius)
}

/// Creature::MoveAwayFromTarget and MotionMaster::MoveDistance. An unreachable
/// destination must leave the current spline and spell alone.
pub(super) fn distance_from(ctx: &ReducerContext, guid: u64, target: u64, yards: f32) -> bool {
    use lyracore_shared::{constants::creature_traits::SESSILE, movement_path};
    let entities = ctx.db.game_world_entity();
    let (Some(mover), Some(victim)) = (entities.guid().find(guid), entities.guid().find(target))
    else {
        return false;
    };
    if mover.dead
        || mover.has_trait(SESSILE)
        || mover.map_id != victim.map_id
        || mover.instance_id != victim.instance_id
        || crate::spell::is_self_movement_suppressed(ctx, guid)
        || super::eventai::movement::intent(ctx, guid).is_some_and(|intent| intent.immobilized)
    {
        return false;
    }
    let from = crate::world::position(ctx, &mover);
    let at = crate::world::position(ctx, &victim);
    let radius = yards + crate::combat::reach::bounding_radius(ctx, &victim);
    let (x, y) = distancing_point((from.x, from.y), (at.x, at.y), radius);
    let z = crate::terrain::snap_z(ctx, mover.map_id, mover.instance_id, x, y, from.z);
    let to = (x, y, z);
    if z > from.z + 10.0
        || !crate::nav::has_los(ctx, mover.map_id, mover.instance_id, at.point(), to)
    {
        return false;
    }
    let speed = crate::modifiers::effective_move_speed(
        ctx,
        guid,
        crate::modifiers::creature_run_speed(ctx, &mover),
    );
    if speed <= 0.0 {
        return false;
    }
    let route = crate::nav::route_path(ctx, mover.map_id, mover.instance_id, from.point(), to, 0.0);
    if !matches!(
        route.step.status,
        crate::nav::RouteStatus::Complete | crate::nav::RouteStatus::Direct
    ) || route.step.clipping.is_some()
        || !arrives(&route.points, to)
    {
        return false;
    }
    let length = movement_path::length(from.point(), &route.points);
    if !length.is_finite() || length <= 0.0 {
        return false;
    }
    let duration_ms = (length / speed * 1000.0).ceil() as u32;
    let course = path_course(ctx, mover.map_id, &route.points, duration_ms, true)
        .backing_off_from(target)
        .held_until_landed(true);
    start(ctx, mover, course);
    if crate::spell::is_casting_a_spell_movement_ends(ctx, guid) {
        crate::spell::break_channel(ctx, guid);
    }
    true
}

/// ScriptCommand_MoveTo sets velocity from the straight distance. MoveSpline's
/// CommonInitializer starts at 1 ms and truncates each segment as it adds it.
pub(super) fn scripted_duration_ms(
    travel_ms: u32,
    speed: f32,
    distance: f32,
    mut from: (f32, f32, f32),
    points: &[(f32, f32, f32)],
) -> u32 {
    let velocity = if travel_ms == 0 || distance <= 0.0 {
        speed
    } else {
        distance / (travel_ms as f32 * 0.001)
    };
    let ms_per_yard = 1000.0 / velocity;
    points.iter().fold(1u32, |elapsed, &to| {
        let length = lyracore_shared::movement_path::distance(from, to);
        from = to;
        elapsed.saturating_add((length * ms_per_yard) as u32)
    })
}

/// PathInfo::BuildPointPath retains a shortfall unless MOVE_FORCE_DESTINATION
/// requests the exact endpoint. A distant forced destination uses a shortcut.
fn finish_route(
    from: (f32, f32, f32),
    to: (f32, f32, f32),
    mut points: Vec<(f32, f32, f32)>,
    options: u32,
) -> Option<Vec<(f32, f32, f32)>> {
    use lyracore_shared::movement_path::distance;
    if options & 0x80 != 0 {
        let mut previous = from;
        let count = points
            .iter()
            .take_while(|&&(x, y, z)| {
                let gentle = (z - previous.2).abs() <= (x - previous.0).hypot(y - previous.1);
                previous = (x, y, z);
                gentle
            })
            .count();
        points.truncate(count);
    }
    if options & 0x40 != 0 {
        let last = points.last_mut()?;
        if distance(*last, to).powi(2) >= 0.3 * distance(from, to).powi(2) {
            return None;
        }
        *last = to;
    } else if points.is_empty() {
        // A blocked move still finalizes its generator and reports the point once.
        points.push(from);
    }
    Some(points)
}

pub(super) fn route_to(
    ctx: &ReducerContext,
    mover: &WorldEntity,
    to: (f32, f32, f32),
    options: u32,
) -> Option<Vec<(f32, f32, f32)>> {
    use lyracore_shared::movement_path;
    let from = (mover.x, mover.y, mover.z);
    let clear = |a, b| crate::nav::route_segment_clear(ctx, mover.map_id, mover.instance_id, a, b);
    let slopes = if options & 0x80 != 0 {
        crate::nav::Slopes::ExcludeSteep
    } else {
        crate::nav::Slopes::AllowSteep
    };
    if !crate::nav::point_path_available(ctx, mover.map_id, from.into(), to.into(), slopes) {
        return finish_route(from, to, vec![to], options);
    }
    let mut points = Vec::new();
    let mut start = from;
    // A navigation query is capped at the length of one normal walking leg.
    // Bound navigation work independently of the packet vertex limit.
    // Each query may return up to 112 yards or 64 vertices.
    for _ in 0..SCRIPT_ROUTE_QUERIES {
        let route =
            crate::nav::scripted_path(ctx, mover.map_id, mover.instance_id, start, to, slopes);
        let Some(&last) = route.points.last() else {
            break;
        };
        let done = arrives(&route.points, to)
            || route.step.clipping.is_some()
            || movement_path::distance(last, to) >= movement_path::distance(start, to)
            || (route.points.len() < movement_path::MAX_POINTS
                && movement_path::length(start, &route.points) < movement_path::MAX_DISTANCE - 0.1);
        points.extend(route.points);
        if done {
            break;
        }
        start = last;
    }
    let points = finish_route(from, to, points, options)?;
    let mut path = Vec::new();
    let mut start = from;
    let mut remaining = points.as_slice();
    while !remaining.is_empty() {
        let next = if options & 0x100 != 0 {
            remaining
                .iter()
                .rposition(|&point| clear(start, point))
                .unwrap_or(0)
        } else {
            0
        };
        start = remaining[next];
        path.push(start);
        remaining = &remaining[next + 1..];
    }
    if options & 0x08 != 0 || path.len() > movement_path::MAX_POINTS {
        return Some(path);
    }
    // MoveSpline times the original vertices. The packet encoder guards
    // zero offsets, so a short final stride need not change the clock.
    match movement_path::wire_points(&path) {
        Some(wire) if wire.len() == path.len() => Some(path),
        Some(wire) => Some(wire),
        None if options & 0x40 != 0 => None,
        None => Some(vec![path[0]]),
    }
}

/// The next walk of a patrol to a point out of reach. None on a deck or on a flying mount, which
/// take a leg in the air.
pub(super) fn patrol_walk(
    ctx: &ReducerContext,
    mover: &WorldEntity,
    from: (f32, f32, f32),
    to: (f32, f32, f32),
) -> Option<Vec<(f32, f32, f32)>> {
    let aboard = mover.movement_flags & lyracore_shared::movement_flags::ON_TRANSPORT != 0;
    if aboard || super::alterac_troops::rider(mover) {
        return None;
    }
    let (map, instance) = (mover.map_id, mover.instance_id);
    let height = |(x, y), near_z| height_at(ctx, mover, (x, y), near_z);
    let to = (to.0, to.1, height((to.0, to.1), to.2));
    let way = crate::nav::route_path(ctx, map, instance, from, to, 0.0);
    Some(grid_or_straight(way, from, to, height, |a, b| {
        let eye = |p: (f32, f32, f32)| [p.0, p.1, p.2 + lyracore_shared::nav::WALK_STEP_UP];
        crate::vmap::collision_ray(ctx, map, instance, eye(a), eye(b)).is_some()
    }))
}

/// `way` if it leads to the point, or is as long as one walk to a further point. Else straight on,
/// so that a patrol never stops for good. If a wall stands there, first along `way` while that leads
/// nearer.
fn grid_or_straight(
    way: crate::nav::RoutePath,
    from: (f32, f32, f32),
    to: (f32, f32, f32),
    height: impl Fn((f32, f32), f32) -> f32,
    wall: impl Fn((f32, f32, f32), (f32, f32, f32)) -> bool,
) -> Vec<(f32, f32, f32)> {
    use lyracore_shared::movement_path::{distance, MAX_DISTANCE};
    const NEARER_YD: f32 = 2.0;
    let left = distance(from, to);
    // The grid has one floor, so its way to a point on a wall can end below it.
    if way.reaches(to) || (left > MAX_DISTANCE && way.fills_a_walk(from)) {
        return way.points;
    }
    let line = straight_walk(from, to, height);
    let ends = way.points.last();
    let nearer = ends.is_some_and(|&end| distance(end, to) < left - NEARER_YD);
    let mut at = from;
    let mut meets_wall = || {
        line.iter()
            .any(|&next| wall(std::mem::replace(&mut at, next), next))
    };
    if nearer && meets_wall() {
        way.points
    } else {
        line
    }
}

/// The straight line to `to`, or as much of it as one walk holds. `height` gives the floor or the
/// ground at a place, near a height.
fn straight_walk(
    from: (f32, f32, f32),
    to: (f32, f32, f32),
    height: impl Fn((f32, f32), f32) -> f32,
) -> Vec<(f32, f32, f32)> {
    use lyracore_shared::movement_path::{distance, wire_points, MAX_DISTANCE};
    let length = distance(from, to);
    let walk = length.min(MAX_DISTANCE);
    let steps = (walk / lyracore_shared::terrain::QUAD).ceil().max(1.0);
    let stride = walk / steps;
    let mut previous_z = from.2;
    let mut points: Vec<_> = (1..=steps as u32)
        .map(|step| {
            let part = step as f32 * stride / length;
            let along = |a: f32, b: f32| a + (b - a) * part;
            let (x, y, line_z) = (
                along(from.0, to.0),
                along(from.1, to.1),
                along(from.2, to.2),
            );
            let z = height((x, y), line_z);
            // A floor that jumps is another one: the ground below a gap in a wall, or above a cave.
            let jump = (z - previous_z).abs();
            let jumps = jump > stride && (line_z - previous_z).abs() < jump;
            previous_z = if jumps { line_z } else { z };
            (x, y, previous_z)
        })
        .collect();
    if walk == length {
        *points.last_mut().expect("at least one step") = to;
    }
    wire_points(&points).unwrap_or(points)
}

fn arrives(points: &[(f32, f32, f32)], to: (f32, f32, f32)) -> bool {
    const ARRIVES_YD: f32 = 0.5;
    points
        .last()
        .is_some_and(|last| (last.0 - to.0).hypot(last.1 - to.1) <= ARRIVES_YD)
}

// Unit::StopMoving ignores finalized and forced splines. Scripted points
// store MOVE_FORCE_DESTINATION (0x40) in ignore_ground.
pub(crate) fn stop_interruptible(ctx: &ReducerContext, mut mover: WorldEntity) {
    let Some(leg) = CreatureSpline::find(ctx, mover.guid) else {
        return;
    };
    if mover.dead
        || (leg.scripted_point && leg.ignore_ground)
        || !crate::world::leg_in_flight(&mover, Some(&leg), crate::time::now_micros(ctx))
    {
        return;
    }
    if place_on_leg(ctx, &mut mover, &leg) {
        halt(ctx, &mover);
        mover.leg_ends_ms = 0;
        mover.update(ctx);
    }
}

/// Ends the mover's leg where the client draws it. The caller writes the mover.
pub(crate) fn stop(ctx: &ReducerContext, mover: &mut WorldEntity) {
    if place_where_rendered(ctx, mover) {
        halt(ctx, mover);
    }
}

/// Stops the mover where the client draws it and turns it toward `point`. The caller writes the
/// mover.
pub(crate) fn stop_facing(ctx: &ReducerContext, mover: &mut WorldEntity, point: (f32, f32)) {
    stop(ctx, mover);
    mover.leg_ends_ms = 0;
    face(ctx, mover, (point.1 - mover.y).atan2(point.0 - mover.x));
}

/// Writes a zero-length spline at the mover's stored position, which tells observers where it is.
pub(crate) fn park(ctx: &ReducerContext, mover: &WorldEntity) {
    let at = (mover.x, mover.y, mover.z);
    let previous = CreatureSpline::find(ctx, mover.guid).map(|s| s.spline_id);
    Origin::of(mover)
        .row(ctx, at, 0, previous)
        .store(ctx, previous.is_some());
}

/// Replaces a leg the mover has with a zero-length spline at its stored position.
pub(crate) fn halt(ctx: &ReducerContext, mover: &WorldEntity) {
    halt_at(
        ctx,
        mover.guid,
        mover.map_id,
        mover.instance_id,
        (mover.x, mover.y, mover.z),
    );
}

/// Replaces a leg the mover has with a zero-length spline at `at`, which may be in another
/// partition than the leg.
pub(crate) fn halt_at(
    ctx: &ReducerContext,
    guid: u64,
    map_id: u32,
    instance_id: u64,
    at: (f32, f32, f32),
) {
    if let Some(previous) = CreatureSpline::find(ctx, guid) {
        let origin = Origin {
            guid,
            map_id,
            instance_id,
            at,
            grid: lyracore_shared::spatial::grid_cell(at.0, at.1),
        };
        origin
            .row(ctx, at, 0, Some(previous.spline_id))
            .store(ctx, true);
    }
}

/// Turns the mover in place, where the client draws it, with a facing spline. The caller writes
/// the mover.
pub(crate) fn face(ctx: &ReducerContext, mover: &mut WorldEntity, orientation: f32) {
    place_where_rendered(ctx, mover);
    mover.orientation = orientation;
    park_facing(ctx, mover, orientation);
}

/// A formation catch-up parks at the new position without sampling the replaced leg.
pub(crate) fn park_facing(ctx: &ReducerContext, mover: &WorldEntity, orientation: f32) {
    let previous = CreatureSpline::find(ctx, mover.guid).map(|s| s.spline_id);
    CreatureSpline {
        facing: true,
        facing_angle: orientation,
        run: mover.movement_flags & lyracore_shared::movement_flags::WALK_MODE == 0,
        ..Origin::of(mover).row(ctx, (mover.x, mover.y, mover.z), 0, previous)
    }
    .store(ctx, previous.is_some());
}

/// Drops the mover's leg row once it no longer moves the mover, so that a position its client
/// reports after a landing is where it is.
pub(crate) fn drop_finished(ctx: &ReducerContext, mover: &WorldEntity) {
    let splines = ctx.db.game_creature_spline();
    let now_micros = crate::time::now_micros(ctx);
    let finished = splines
        .guid()
        .find(mover.guid)
        .filter(|leg| !crate::world::leg_in_flight(mover, Some(leg), now_micros));
    if let Some(leg) = finished {
        CreatureSpline::remove(ctx, mover.guid);
        crate::aoi::held::touched(ctx, mover.guid, Some(mover));
        charge_landed(ctx, mover, leg.charge_victim);
    }
}

/// Starts the attack that a Charge leads into. The creature tick or the client's report can end
/// the leg first, and only the one that ends it calls this.
pub(crate) fn charge_landed(ctx: &ReducerContext, mover: &WorldEntity, victim: u64) {
    // ChargeMovementGenerator::Finalize honors a changed player selection.
    if victim != 0 && (!mover.is_player() || mover.target_guid == victim) {
        let _ = crate::combat::engage::start_melee_attack(ctx, mover.guid, victim);
    }
}

/// Moves the mover to where the client draws it on its current leg, and stamps its move time when
/// that leg is still in flight. Only a travel leg needs a stop packet. A sleeper wakes first.
/// A stored facing, park or halt already stands at the stored position.
pub(crate) fn place_where_rendered(ctx: &ReducerContext, mover: &mut WorldEntity) -> bool {
    let Some(leg) = CreatureSpline::find(ctx, mover.guid) else {
        if mover.sleeps() {
            super::patrol_sleep::awake_unit(ctx, mover.guid);
            if let Some(woken) = crate::pass::unit(ctx, mover.guid) {
                mover.stand_where(&woken);
            }
        }
        return false;
    };
    place_on_leg(ctx, mover, &leg)
}

fn place_on_leg(ctx: &ReducerContext, mover: &mut WorldEntity, leg: &CreatureSpline) -> bool {
    if crate::world::moving_leg(mover, Some(leg)).is_none() {
        return false;
    }
    let clock = if crate::world::leg_in_flight(mover, Some(leg), crate::time::now_micros(ctx)) {
        MoveClock::realm(ctx, mover, crate::time::now_ms_u32(ctx))
    } else {
        MoveClock::Unchanged
    };
    if let Some(stop) = super::cycle::stop_on_stored_leg(ctx, leg) {
        place_stopped(mover, stop, clock);
    }
    true
}

pub(crate) fn place_stopped(mover: &mut WorldEntity, stop: super::cycle::Stop, clock: MoveClock) {
    mover
        .place(stop.at.x, stop.at.y, stop.at.z, clock)
        .unexplored();
    if let Some(heading) = stop.heading {
        mover.orientation = heading;
    }
}

// The client ignores a replacement spline whose id does not exceed the previous one.
pub(crate) fn next_spline_id(now_ms: u32, previous: u32) -> u32 {
    now_ms.max(previous.wrapping_add(1))
}

struct Origin {
    guid: u64,
    map_id: u32,
    instance_id: u64,
    at: (f32, f32, f32),
    grid: (i32, i32),
}

impl Origin {
    fn of(mover: &WorldEntity) -> Self {
        Origin {
            guid: mover.guid,
            map_id: mover.map_id,
            instance_id: mover.instance_id,
            at: (mover.x, mover.y, mover.z),
            grid: (mover.grid_x, mover.grid_y),
        }
    }

    fn row(
        &self,
        ctx: &ReducerContext,
        to: (f32, f32, f32),
        dur_ms: u32,
        previous: Option<u32>,
    ) -> CreatureSpline {
        let now_ms = crate::time::now_ms_u32(ctx);
        let spline_id = previous.map_or(now_ms, |id| next_spline_id(now_ms, id));
        CreatureSpline {
            guid: self.guid,
            start_micros: crate::time::now(ctx).to_micros_since_unix_epoch() as u64,
            dur_ms,
            sx: self.at.0,
            sy: self.at.1,
            sz: self.at.2,
            dx: to.0,
            dy: to.1,
            dz: to.2,
            map_id: self.map_id,
            instance_id: self.instance_id,
            grid_x: self.grid.0,
            grid_y: self.grid.1,
            cell: lyracore_shared::spatial::grid_cell_id(self.grid.0, self.grid.1),
            spline_id,
            run: false,
            facing: false,
            facing_angle: 0.0,
            path: None,
            back_off_from: 0,
            inform_point: None,
            flying: false,
            ignore_ground: false,
            scripted_point: false,
            charge_victim: 0,
            walk_speed: lyracore_shared::constants::speeds::WALK,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{finish_route, next_spline_id, place_stopped, scripted_duration_ms, straight_walk};
    use crate::creatures::cycle::{Point, Stop};
    use crate::world::MoveClock;
    use crate::WorldEntity;
    use lyracore_shared::spatial;

    fn creature_stored_at(x: f32) -> WorldEntity {
        let (grid_x, grid_y) = spatial::grid_cell(x, 0.0);
        let mut creature = crate::helpers::tests::entity(42, 0, 0, grid_x, grid_y);
        creature.x = x;
        creature.cell = spatial::grid_cell_id(grid_x, grid_y);
        creature
    }

    /// A wall 20 yd high with a floor at 95 and a gap from 30 to 38 yd, over ground at 75.
    fn city_wall((x, _): (f32, f32), near_z: f32) -> f32 {
        let on_wall = near_z > 90.0 && !(30.0..38.0).contains(&x);
        if on_wall {
            95.0
        } else {
            75.0
        }
    }

    #[test]
    fn a_way_that_ends_early_is_taken_only_round_a_wall_and_only_nearer() {
        use crate::nav::{RoutePath, RouteStep};
        let (from, to) = ((0.0, 0.0, 0.0), (80.0, 0.0, 0.0));
        let walk = |end: (f32, f32, f32), wall_x: f32| {
            let way = RoutePath {
                step: RouteStep::unmoved((0.0, 0.0)),
                points: vec![end],
            };
            let wall = |a: (f32, f32, f32), b: (f32, f32, f32)| a.0 < wall_x && b.0 >= wall_x;
            super::grid_or_straight(way, from, to, |_, _| 0.0, wall)
        };
        let round = (30.0, 20.0, 0.0);
        assert_eq!(walk(round, 40.0), [round], "round the wall");
        for (end, wall_x) in [(round, 500.0), ((0.0, 20.0, 0.0), 40.0)] {
            assert_eq!(walk(end, wall_x).last(), Some(&to), "straight on");
        }
    }

    #[test]
    fn a_straight_walk_stays_on_the_wall_between_its_points() {
        let points = straight_walk((0.0, 0.0, 96.8), (56.0, 0.0, 93.3), city_wall);
        assert!(points.len() > 10 && points.last() == Some(&(56.0, 0.0, 93.3)));
        for &(x, _, z) in &points[..points.len() - 1] {
            let over_gap = (30.0..38.0).contains(&x);
            let floor = if over_gap { 94.0..97.0 } else { 94.7..95.3 };
            assert!(floor.contains(&z), "{points:?}");
        }
    }

    #[test]
    fn a_straight_walk_stays_in_a_cave_below_a_gap_in_its_floor() {
        let cave = |(x, _): (f32, f32), _| if x > 40.0 { 90.0 } else { 10.0 };
        let points = straight_walk((0.0, 0.0, 10.0), (80.0, 0.0, 14.0), cave);
        assert!(
            points.iter().all(|p| (9.9..14.1).contains(&p.2)),
            "{points:?}"
        );
    }

    #[test]
    fn a_straight_walk_follows_the_ground_over_a_hill_and_through_a_valley() {
        for rise in [12.0, -12.0] {
            let ground = |(x, _): (f32, f32), _| rise * (x / 80.0 * std::f32::consts::PI).sin();
            let points = straight_walk((0.0, 0.0, 0.0), (80.0, 0.0, 0.0), ground);
            let near = |p: &(f32, f32, f32)| (p.2 - ground((p.0, p.1), 0.0)).abs() < 0.5;
            assert!(points.iter().all(near), "{points:?}");
        }
    }

    #[test]
    fn a_straight_walk_ends_where_one_packet_does() {
        let points = straight_walk((0.0, 0.0, 5.0), (300.0, 0.0, 5.0), |_, _| 5.0);
        assert!((points.last().unwrap().0 - 112.0).abs() < 0.3 && points.len() <= 64);
    }

    #[test]
    fn distancing_uses_the_target_as_center_even_when_already_farther_away() {
        let target = (4.0, 3.0);
        assert_eq!(
            super::distancing_point((4.0, -20.0), target, 12.0),
            (4.0, -9.0)
        );
        assert_eq!(super::distancing_point(target, target, 15.0), (19.0, 3.0));
    }

    #[test]
    fn a_stop_past_a_cell_edge_moves_the_creature_into_the_next_cell() {
        let mut creature = creature_stored_at(15.0);
        let before = (creature.grid_x, creature.cell);
        place_stopped(
            &mut creature,
            Stop {
                at: Point {
                    x: 20.0,
                    y: 0.0,
                    z: 0.0,
                },
                heading: Some(1.5),
            },
            MoveClock::Unchanged,
        );
        let (grid_x, grid_y) = spatial::grid_cell(20.0, 0.0);
        assert_ne!(before.0, grid_x, "the stop must cross the cell edge");
        assert_eq!((creature.x, creature.y, creature.z), (20.0, 0.0, 0.0));
        assert_eq!((creature.grid_x, creature.grid_y), (grid_x, grid_y));
        assert_eq!(creature.cell, spatial::grid_cell_id(grid_x, grid_y));
        assert_ne!(creature.cell, before.1);
        assert_eq!(creature.orientation, 1.5);
    }

    #[test]
    fn a_stop_without_a_heading_keeps_the_creatures_facing() {
        let mut creature = creature_stored_at(15.0);
        creature.orientation = 0.7;
        place_stopped(
            &mut creature,
            Stop {
                at: Point {
                    x: 15.0,
                    y: 0.0,
                    z: 0.0,
                },
                heading: None,
            },
            MoveClock::Unchanged,
        );
        assert_eq!(creature.orientation, 0.7);
    }

    #[test]
    fn a_stop_in_the_same_millisecond_as_its_leg_still_gets_a_newer_spline_id() {
        assert_eq!(next_spline_id(60_000, 60_000), 60_001);
        assert_eq!(next_spline_id(60_000, 59_000), 60_000);
    }

    #[test]
    fn a_scripted_moves_travel_time_covers_the_straight_distance_and_a_route_takes_longer() {
        let from = (0.0, 0.0, 0.0);
        let to = (10.0, 0.0, 0.0);
        let route = [(12.5, 0.0, 0.0), to];
        assert_eq!(scripted_duration_ms(4_000, 7.0, 0.0, from, &[from]), 1);
        assert_eq!(scripted_duration_ms(0, 7.0, 0.0, from, &[from]), 1);
        assert_eq!(scripted_duration_ms(4_000, 7.0, 10.0, from, &[to]), 4_001);
        assert_eq!(scripted_duration_ms(4_000, 7.0, 10.0, from, &route), 6_001);
        assert_eq!(scripted_duration_ms(0, 2.5, 10.0, from, &[to]), 4_001);
        assert_eq!(scripted_duration_ms(0, 2.5, 10.0, from, &route), 6_001);
        // An eight-yard surface distance over four seconds moves the
        // centre ten yards at two yards per second. Inside the radius,
        // MonsterMoveWithSpeed uses the mover's speed.
        assert_eq!(scripted_duration_ms(4_000, 7.0, 8.0, from, &[to]), 5_001);
        assert_eq!(scripted_duration_ms(4_000, 2.5, 0.0, from, &[to]), 4_001);
        // Two 1.5 ms segments each contribute only one whole millisecond.
        assert_eq!(
            scripted_duration_ms(0, 1000.0, 3.0, from, &[(1.5, 0.0, 0.0), (3.0, 0.0, 0.0)]),
            3
        );
    }

    #[test]
    fn incomplete_script_routes_stop_short_or_force_only_the_final_segment() {
        let from = (0.0, 0.0, 0.0);
        let to = (10.0, 0.0, 0.0);
        let bend = (3.0, 1.0, 0.0);
        let near = (9.0, 0.0, 0.0);
        assert_eq!(
            finish_route(from, to, vec![bend, near], 0),
            Some(vec![bend, near])
        );
        assert_eq!(
            finish_route(from, to, vec![bend, near], 0x40),
            Some(vec![bend, to])
        );
        assert_eq!(finish_route(from, to, vec![bend], 0x40), None);
        assert_eq!(
            finish_route(from, to, vec![bend, (4.0, 1.0, 2.0)], 0x80),
            Some(vec![bend])
        );
        assert_eq!(finish_route(from, to, vec![], 0), Some(vec![from]));
    }
}
