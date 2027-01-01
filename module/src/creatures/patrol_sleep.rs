//! A patrol that nobody is near sleeps, and its place follows the clock.
//!
//! A sleeping leader keeps its unit row: `wp_target` is the next point of its route, and
//! `leg_ends_ms` is when it leaves the point before. Its `cell` names no cell of any map, so a
//! reader that goes by cell never meets it, and [`crate::world::position`] reads the timetable.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

use spacetimedb::ReducerContext;

use super::cycle::{can_fly, formation_slot, Point, PATROL_REACH_YD};
use super::eventai::mobility::change_state;
use super::eventai::movement;
use super::patrol::{
    game_creature_patrol, ground_slot, members, slot, unit_of, CreatureFormation, CreaturePatrol,
};
use super::tick::{game_creature_spline, WakeCenter};
use crate::world::{MoveClock, Position, SLEEPING_FOLLOWER, SLEEPING_LEADER};
use crate::{
    game_aura, game_creature_ai_state, game_creature_spawn, game_melee_attack, game_world_entity,
    CreatureSpawn, WorldEntity,
};

mod quiet;
mod timetable;

use quiet::Rest;
use timetable::{Cursor, Pace, Place, Timetable};

/// How far outside the awake range a group wakes, and falls asleep again.
const WAKE_MARGIN_YD: f32 = 50.0;
const SLEEP_MARGIN_YD: f32 = 100.0;
/// What a viewer can see of a creature in the open world, with room for the size of both.
const SIGHT_YD: f32 = 120.0;
/// A new life first runs what its spawn starts.
const SETTLE_MICROS: i64 = 10_000_000;
/// A height further off than this is another floor.
const FLOOR_YD: f32 = 5.0;

struct Sleeper {
    map_id: u32,
    timetable: Timetable,
    cursor: Cursor,
    // A slot can be gone by the time the leader wakes.
    followers: Vec<(u64, CreatureFormation)>,
    /// The distance of the furthest follower.
    reach: f32,
}

thread_local! {
    /// Only the creature pass removes entries. Other calls can roll back after a wake.
    static SLEEPERS: RefCell<Option<BTreeMap<u64, Option<Sleeper>>>> = const { RefCell::new(None) };
}

/// Drops what the imported creature data gave. The next reader builds it again.
pub(crate) fn forget_imported() {
    SLEEPERS.take();
    quiet::forget();
}

impl Sleeper {
    fn of(
        ctx: &ReducerContext,
        leader: &WorldEntity,
        followers: Vec<(u64, CreatureFormation)>,
    ) -> Option<Self> {
        let route = quiet::route(ctx, leader.guid);
        let gaits: Vec<_> = route.iter().map(|at| quiet::gait_at(ctx, at)).collect();
        let pace = Pace {
            walk: crate::modifiers::creature_walk_speed(ctx, leader),
            run: crate::modifiers::effective_move_speed(
                ctx,
                leader.guid,
                crate::modifiers::creature_run_speed(ctx, leader),
            ),
        };
        let runs = super::cycle::runs_when_idle(ctx, leader);
        let reach = followers
            .iter()
            .map(|(_, slot)| slot.distance)
            .fold(0.0, f32::max);
        Some(Sleeper {
            map_id: leader.map_id,
            timetable: Timetable::build(&route, &gaits, runs, pace)?,
            cursor: stored_cursor(leader),
            followers,
            reach,
        })
    }

    fn place(&self, now_ms: u32) -> Option<Place> {
        self.timetable.place(self.cursor, now_ms)
    }

    fn within(&self, now_ms: u32, (x, y): (f32, f32), yards: f32) -> bool {
        let yards = yards + self.reach;
        self.timetable.passes(x, y, yards)
            && self
                .place(now_ms)
                .is_none_or(|place| (place.at.x - x).hypot(place.at.y - y) < yards)
    }
}

/// The stored place of a unit that is awake, or that lies where it fell asleep.
fn stored(unit: &WorldEntity) -> (Point, f32) {
    let at = Position::stored(unit);
    let point = Point {
        x: at.x,
        y: at.y,
        z: at.z,
    };
    (point, at.orientation)
}

fn stored_cursor(leader: &WorldEntity) -> Cursor {
    Cursor {
        next: leader.wp_target,
        leaves_ms: leader.leg_ends_ms,
    }
}

fn sleeping_units(ctx: &ReducerContext, through: i64) -> Vec<WorldEntity> {
    let of_map = |map: u32| {
        let cells = (map, 0u64, SLEEPING_LEADER..=through);
        ctx.db.game_world_entity().by_cell().filter(cells)
    };
    [0u32, 1].into_iter().flat_map(of_map).collect()
}

/// Whether the memory holds each sleeping leader with the cursor of its row.
fn memory_matches(ctx: &ReducerContext) -> bool {
    let rows = sleeping_units(ctx, SLEEPING_LEADER);
    with_sleepers(ctx, |held| {
        rows.iter().all(|row| {
            held.get(&row.guid).is_some_and(|sleeper| {
                let cursor = stored_cursor(row);
                sleeper
                    .as_ref()
                    .is_none_or(|asleep| asleep.cursor == cursor)
            })
        })
    })
}

fn with_sleepers<T>(
    ctx: &ReducerContext,
    read: impl FnOnce(&mut BTreeMap<u64, Option<Sleeper>>) -> T,
) -> T {
    if SLEEPERS.with_borrow(Option::is_none) {
        let rows = sleeping_units(ctx, SLEEPING_FOLLOWER);
        let mut sleepers = BTreeMap::new();
        let mut linked = BTreeSet::new();
        for head in rows.iter().filter(|row| row.cell == SLEEPING_LEADER) {
            let group = followers(ctx, head.guid);
            linked.extend(group.iter().map(|(guid, _)| *guid));
            sleepers.insert(head.guid, Sleeper::of(ctx, head, group));
        }
        // An import can remove a slot while the group sleeps. No leader will wake that follower.
        for unit in rows {
            if unit.cell == SLEEPING_FOLLOWER && !linked.contains(&unit.guid) {
                sleepers.insert(unit.guid, None);
            }
        }
        SLEEPERS.set(Some(sleepers));
    }
    SLEEPERS.with_borrow_mut(|held| read(held.get_or_insert_default()))
}

fn place_of(ctx: &ReducerContext, leader: u64) -> Option<Place> {
    let now = crate::time::now_ms_u32(ctx);
    with_sleepers(ctx, |held| held.get(&leader)?.as_ref()?.place(now))
}

fn leader_of(ctx: &ReducerContext, guid: u64) -> u64 {
    slot(ctx, guid)
        .filter(|slot| slot.moves_in_formation())
        .map_or(guid, |slot| {
            unit_of(ctx, slot.leader_guid).unwrap_or(slot.leader_guid)
        })
}

/// The followers that are in the world, with their slots. A formation names authored spawns.
fn followers(ctx: &ReducerContext, leader: u64) -> Vec<(u64, CreatureFormation)> {
    let Some(own) = slot(ctx, leader)
        .filter(|slot| slot.source_guid == slot.leader_guid && slot.moves_in_formation())
    else {
        return Vec::new();
    };
    members(ctx, 0, own.leader_guid)
        .into_iter()
        .filter(|slot| slot.source_guid != own.leader_guid && slot.moves_in_formation())
        .filter_map(|slot| Some((unit_of(ctx, slot.source_guid)?, slot)))
        .collect()
}

/// Where the timetable puts a sleeping unit.
pub(crate) fn sleeping_position(ctx: &ReducerContext, unit: &WorldEntity) -> Position {
    let Some(place) = place_of(ctx, leader_of(ctx, unit.guid)) else {
        return Position::stored(unit);
    };
    let (at, orientation) = match slot(ctx, unit.guid).filter(|_| unit.cell == SLEEPING_FOLLOWER) {
        Some(slot) => (
            formation_slot(place.at, place.heading, slot.distance, slot.angle),
            place.heading,
        ),
        None => (place.at, place.facing),
    };
    Position {
        x: at.x,
        y: at.y,
        z: at.z,
        orientation,
    }
}

/// Whether a new life of the spawn runs without a player near.
pub(crate) fn starts_awake(ctx: &ReducerContext, spawn: &CreatureSpawn) -> bool {
    if !quiet::is_active_spawn(ctx, spawn) {
        return false;
    }
    let leader = leader_of(ctx, spawn.guid);
    // The new life can have another entry.
    quiet::forget_group(leader);
    match quiet::rest_of(ctx, leader) {
        Rest::InPlace => return false,
        Rest::Never => return true,
        Rest::OnRoute => {}
    }
    // The group goes on together, and a follower can have rested without its leader.
    wake_group(ctx, leader);
    let states = ctx.db.game_creature_ai_state();
    for guid in
        std::iter::once(leader).chain(followers(ctx, leader).into_iter().map(|(guid, _)| guid))
    {
        if states.creature_guid().find(guid).is_some() {
            change_state(ctx, guid, |state| state.active_object = true);
        }
    }
    true
}

/// Puts the unit and its group back in the world, if they sleep. Whoever writes a unit it found by
/// guid needs this first. [`WorldEntity::update`] does it for each writer.
pub(crate) fn awake_unit(ctx: &ReducerContext, guid: u64) {
    if crate::pass::unit(ctx, guid).is_some_and(|unit| unit.sleeps()) {
        wake_group(ctx, leader_of(ctx, guid));
    }
}

/// Wakes the groups a viewer sees from `eye`, before it takes its Grants. The creature pass wakes
/// what a moving viewer comes near. This is for a viewer that appears.
pub(crate) fn wake_in_sight(ctx: &ReducerContext, map_id: u32, instance_id: u64, eye: Position) {
    if instance_id == 0 && map_id <= 1 {
        wake_near(ctx, &[(map_id, 0, eye.x, eye.y, SIGHT_YD)], 0.0);
    }
}

fn wake_near(ctx: &ReducerContext, watched: &[WakeCenter], margin: f32) -> Vec<u64> {
    let now = crate::time::now_ms_u32(ctx);
    let due: Vec<u64> = with_sleepers(ctx, |held| {
        held.iter()
            .filter(|(_, sleeper)| {
                sleeper.as_ref().is_none_or(|sleeper| {
                    watched.iter().any(|&(map, instance, x, y, radius)| {
                        (map, instance) == (sleeper.map_id, 0)
                            && sleeper.within(now, (x, y), radius + margin)
                    })
                })
            })
            .map(|(&leader, _)| leader)
            .collect()
    });
    for &leader in &due {
        wake_group(ctx, leader);
    }
    due
}

/// Runs with the first slice of each creature tick, two times a second. `watched` holds what a
/// Character sees or could see soon.
pub(super) fn pass(ctx: &ReducerContext, watched: &[WakeCenter], sense: bool) {
    // Calls that the Module before a publish still had in its queue can commit after this one has
    // read the rows.
    if sense && !memory_matches(ctx) {
        SLEEPERS.take();
    }
    let woken = wake_near(ctx, watched, WAKE_MARGIN_YD);
    with_sleepers(ctx, |held| {
        for leader in woken {
            held.remove(&leader);
        }
    });
    if !sense {
        return;
    }
    let leaders: BTreeSet<u64> = ctx
        .db
        .game_creature_ai_state()
        .by_active_object()
        .filter(&true)
        .filter(|state| !state.wakes_cells)
        .map(|state| leader_of(ctx, state.creature_guid))
        .collect();
    for leader in leaders {
        if quiet::rest_of(ctx, leader) == Rest::OnRoute {
            fall_asleep(ctx, leader, watched);
        }
    }
    #[cfg(feature = "conformance_test_fixture")]
    audit(ctx);
}

fn fall_asleep(ctx: &ReducerContext, leader: u64, watched: &[WakeCenter]) {
    let far = |unit: &WorldEntity| {
        let at = crate::world::position(ctx, unit);
        !watched.iter().any(|&(map, instance, x, y, radius)| {
            (map, instance) == (unit.map_id, unit.instance_id)
                && (at.x - x).hypot(at.y - y) < radius + SLEEP_MARGIN_YD
        })
    };
    let mut group = Vec::new();
    let slots = followers(ctx, leader);
    for guid in std::iter::once(leader).chain(slots.iter().map(|(guid, _)| *guid)) {
        // A pool or a game event can hold the leader back.
        let Some(unit) = crate::pass::unit(ctx, guid) else {
            continue;
        };
        if !far(&unit) || !settled(ctx, &unit) {
            return;
        }
        group.push(unit);
    }
    if let Some(head) = group.first().filter(|head| head.guid == leader) {
        let now = crate::time::now_ms_u32(ctx);
        let at = crate::world::position(ctx, head);
        let at = Point {
            x: at.x,
            y: at.y,
            z: at.z,
        };
        let leg = ctx.db.game_creature_spline().guid().find(leader);
        let walks = crate::world::leg_in_flight(head, leg.as_ref(), crate::time::now_micros(ctx));
        let Some(mut sleeper) = Sleeper::of(ctx, head, slots) else {
            return;
        };
        let cursor = sleeper
            .timetable
            .cursor(head.wp_target, at, walks, head.leg_ends_ms, now);
        let Some(cursor) = cursor else {
            return;
        };
        sleeper.cursor = cursor;
        for unit in &group {
            let mut unit = WorldEntity::clone(unit);
            super::leg::place_where_rendered(ctx, &mut unit);
            super::tick::CreatureSpline::remove(ctx, unit.guid);
            if unit.guid == leader {
                unit.sleep_in(SLEEPING_LEADER);
                unit.leg_ends_ms = cursor.leaves_ms;
            } else {
                unit.sleep_in(SLEEPING_FOLLOWER);
                unit.leg_ends_ms = 0;
            }
            unit.update(ctx);
        }
        with_sleepers(ctx, |held| held.insert(leader, Some(sleeper)));
    }
    // Followers without a leader stand still, so their cells can wake them.
    for unit in &group {
        change_state(ctx, unit.guid, |state| state.active_object = false);
    }
}

/// Whether the unit does nothing but walk its route.
fn settled(ctx: &ReducerContext, unit: &WorldEntity) -> bool {
    let guid = unit.guid;
    let now = crate::time::now_micros(ctx) as i64;
    let at_rest = !unit.dead
        && !unit.in_combat()
        && !unit.regeneration_pending
        && unit.health == unit.max_health
        && unit.owner_guid == 0
        && unit.visibility_milliyards == 0
        && unit.world_entry_micros + SETTLE_MICROS < now;
    at_rest
        && ctx
            .db
            .game_creature_spawn()
            .guid()
            .find(guid)
            .is_some_and(|spawn| spawn.entry == unit.entry)
        && ctx
            .db
            .game_melee_attack()
            .attacker_guid()
            .find(guid)
            .is_none()
        && movement::intent_of(ctx, unit).is_none_or(|intent| intent.follows_its_spawn())
        && !super::eventai::edges::acts(ctx, guid)
        && !super::u2_b::changed(ctx, guid)
        && !crate::spell::is_non_melee_spell_casting(ctx, guid)
        && !ctx.db.game_aura().by_target().filter(guid).any(|aura| {
            aura.caster_guid != guid && aura.expires_at.to_micros_since_unix_epoch() != i64::MAX
        })
        && ctx
            .db
            .game_world_entity()
            .by_owner_guid()
            .filter(guid)
            .next()
            .is_none()
}

fn wake_group(ctx: &ReducerContext, leader: u64) {
    let units = ctx.db.game_world_entity();
    let find = |guid: u64| units.guid().find(guid).filter(WorldEntity::sleeps);
    let mut heading = None;
    if let Some(head) = find(leader) {
        if head.cell == SLEEPING_FOLLOWER {
            stand_up(ctx, head, None);
            return;
        }
        let place = place_of(ctx, leader);
        heading = place.map(|place| place.heading);
        match place {
            Some(place) => wake_leader(ctx, head, place),
            None => stand_up(ctx, head, None),
        }
    }
    let slots = with_sleepers(ctx, |held| {
        Some(held.get(&leader)?.as_ref()?.followers.clone())
    });
    for (guid, slot) in slots.unwrap_or_else(|| followers(ctx, leader)) {
        let Some(unit) = find(guid) else {
            continue;
        };
        let beside = crate::pass::unit(ctx, leader).map(|head| {
            let (from, facing) = stored(&head);
            let heading = heading.unwrap_or(facing);
            let at = formation_slot(from, heading, slot.distance, slot.angle);
            if can_fly(ctx, &unit) {
                return (at, heading);
            }
            let to = ground_slot(ctx, unit.map_id, 0, from, at);
            let same_floor = (to.z - from.z).abs() < FLOOR_YD + slot.distance;
            (if same_floor { to } else { from }, heading)
        });
        stand_up(ctx, unit, beside);
    }
}

fn wake_leader(ctx: &ReducerContext, mut head: WorldEntity, place: Place) {
    let guid = head.guid;
    let at = footing(ctx, &head, &place);
    head.wp_target = place.cursor.next;
    // A walker sets off from where it stands. One that rests has the end of its wait here.
    head.leg_ends_ms = place.cursor.leaves_ms;
    stand_up(ctx, head, Some((at, place.facing)));
    // After a fight a leader goes back to the last point it reached.
    ctx.db
        .game_creature_patrol()
        .creature_guid()
        .insert_or_update(CreaturePatrol {
            creature_guid: guid,
            reached_waypoint: place.reached.0,
            wander_ends_ms: None,
            wander_steps: 0,
        });
    let sets_gait = with_sleepers(ctx, |held| {
        let sleeper = held.get(&guid).and_then(Option::as_ref);
        sleeper.is_some_and(|sleeper| sleeper.timetable.sets_gait)
    });
    if sets_gait {
        movement::set_idle_gait(ctx, guid, place.runs);
    }
}

/// Only a walker far from the next point needs a route across the ground.
fn footing(ctx: &ReducerContext, leader: &WorldEntity, place: &Place) -> Point {
    let ((_, from), at) = (place.reached, place.at);
    let left_yd = (place.to.x - at.x).hypot(place.to.y - at.y);
    if place.walked_yd == 0.0 || left_yd <= PATROL_REACH_YD || can_fly(ctx, leader) {
        return at;
    }
    let step = crate::nav::nav_step(
        ctx,
        leader.map_id,
        leader.instance_id,
        (from.x, from.y),
        (at.x, at.y),
        place.walked_yd,
        0.0,
        from.z,
    );
    let (x, y) = super::habitat::step(ctx, leader, (from.x, from.y), step);
    let z = super::leg::height_at(ctx, leader, (x, y), at.z);
    let same_floor = (z - at.z).abs() < FLOOR_YD;
    Point {
        x,
        y,
        z: if same_floor { z } else { at.z },
    }
}

fn stand_up(ctx: &ReducerContext, mut unit: WorldEntity, place: Option<(Point, f32)>) {
    let guid = unit.guid;
    // A follower that lost its group may no longer need to run without a player near.
    let active = place.is_some()
        || unit.cell == SLEEPING_LEADER
        || ctx
            .db
            .game_creature_spawn()
            .guid()
            .find(guid)
            .is_some_and(|spawn| quiet::is_active_spawn(ctx, &spawn));
    let (at, facing) = place.unwrap_or_else(|| stored(&unit));
    unit.place(at.x, at.y, at.z, MoveClock::Unchanged)
        .unexplored();
    unit.turn(facing);
    unit.wake(ctx);
    if active {
        change_state(ctx, guid, |state| state.active_object = true);
    }
}

impl WorldEntity {
    /// Gives a row that was read asleep the place the unit woke at.
    pub(crate) fn stand_where(&mut self, woken: &Self) {
        let (at, facing) = stored(woken);
        self.place(at.x, at.y, at.z, MoveClock::Unchanged)
            .unexplored();
        self.turn(facing);
        self.wp_target = woken.wp_target;
        self.leg_ends_ms = woken.leg_ends_ms;
    }
}

/// Refuses a sleeper that something acts on. A writer that skips the unit row skips the wake too.
#[cfg(feature = "conformance_test_fixture")]
fn audit(ctx: &ReducerContext) {
    assert!(
        memory_matches(ctx),
        "a sleeping leader is not in memory as its row says"
    );
    for unit in sleeping_units(ctx, SLEEPING_FOLLOWER) {
        let states = ctx.db.game_creature_ai_state();
        let active = states
            .creature_guid()
            .find(unit.guid)
            .is_some_and(|state| state.active_object);
        assert!(
            !active && settled(ctx, &unit),
            "{} sleeps while something acts on it: call `awake_unit` first",
            unit.guid
        );
    }
}
