use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

use lyracore_protocol::messages::vanilla::TransportInfo;
use lyracore_shared::movement_flags::ON_TRANSPORT;
use spacetimedb::{reducer, table, ReducerContext, ScheduleAt, Table, TimeDuration, Timestamp};

use crate::game_creature_spline;
use crate::outside_writes::Derived;
use crate::taxi::game_taxi_path_node;
use crate::world::{game_world_entity, MoveClock, WorldEntity};

pub(crate) mod timetable;

use timetable::{PathPoint, Pose, Timetable};

const CARRY_TICK_MICROS: i64 = 500_000;
const BOARDING_REACH_YD: f32 = 30.0;

#[table(accessor = game_transport_animation, index(accessor = by_entry, btree(columns = [entry])))]
pub struct TransportAnimation {
    #[primary_key]
    pub key: u64,
    pub entry: u32,
    pub time_ms: u32,
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

#[table(
    accessor = game_elevator_passenger,
    name = "volatile_game_elevator_passenger",
    index(accessor = by_elevator, btree(columns = [elevator])),
)]
pub struct ElevatorPassenger {
    #[primary_key]
    pub character_guid: u64,
    pub elevator: u64,
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub orientation: f32,
}

crate::outside_table_catalog!(game_transport_animation, game_elevator_passenger);
crate::character_owned!(delete, fn sweep_delete_game_elevator_passenger(ctx, character_guid) {
    ctx.db.game_elevator_passenger().character_guid().delete(character_guid);
});
crate::character_owned!(not_transported, fn sweep_transfer_game_elevator_passenger());

pub(crate) fn elevator_age(ctx: &ReducerContext, object: &crate::gameobject::GameObject) -> u64 {
    (crate::time::now(ctx)
        .to_micros_since_unix_epoch()
        .saturating_sub(object.created_at.to_micros_since_unix_epoch()))
    .max(0) as u64
        / 1000
}

fn animated_offset(
    nodes: &[TransportAnimation],
    elapsed: u64,
    rotation: [f32; 4],
) -> Option<[f32; 3]> {
    let duration = u64::from(nodes.last()?.time_ms);
    let at = elapsed.checked_rem(duration)? as u32;
    let index = nodes.partition_point(|n| n.time_ms < at);
    let next = nodes.get(index)?;
    let prev = &nodes[index.saturating_sub(1)];
    let fraction = if prev.time_ms == next.time_ms {
        0.0
    } else {
        (at - prev.time_ms) as f32 / (next.time_ms - prev.time_ms) as f32
    };
    let x = prev.x + (next.x - prev.x) * fraction;
    let y = prev.y + (next.y - prev.y) * fraction;
    let z = prev.z + (next.z - prev.z) * fraction;
    // ElevatorTransport::Update applies the local quaternion and reverses the vanilla Y axis.
    let [i, j, k, w] = rotation;
    let (a, b, c) = (
        2.0 * (j * z - k * y),
        2.0 * (k * x - i * z),
        2.0 * (i * y - j * x),
    );
    Some([
        x + w * a + j * c - k * b,
        -(y + w * b + k * a - i * c),
        z + w * c + i * b - j * a,
    ])
}

fn elevator_pose(ctx: &ReducerContext, id: u64) -> Option<(Pose, crate::gameobject::GameObject)> {
    use crate::gameobject::{game_gameobject, game_gameobject_template};
    let object = ctx
        .db
        .game_gameobject()
        .guid()
        .find(id)
        .filter(|o| !o.despawned)?;
    let entry = object.template_entry;
    if ctx
        .db
        .game_gameobject_template()
        .entry()
        .find(entry)?
        .type_id
        != lyracore_shared::constants::go_type::ELEVATOR
    {
        return None;
    }
    let mut nodes: Vec<_> = ctx
        .db
        .game_transport_animation()
        .by_entry()
        .filter(entry)
        .collect();
    nodes.sort_unstable_by_key(|n| n.time_ms);
    let [dx, dy, dz] = animated_offset(
        &nodes,
        elevator_age(ctx, &object),
        [
            object.rotation_0,
            object.rotation_1,
            object.rotation_2,
            object.rotation_3,
        ],
    )?;
    Some((
        Pose {
            map_id: object.map_id,
            position: [object.x + dx, object.y + dy, object.z + dz],
            orientation: object.orientation,
        },
        object,
    ))
}

impl ElevatorPassenger {
    pub(crate) fn offset(&self) -> [f32; 4] {
        [self.x, self.y, self.z, self.orientation]
    }

    fn destination(
        &self,
        ctx: &ReducerContext,
        pose: Pose,
        object: &crate::gameobject::GameObject,
        map: u32,
        instance: u64,
    ) -> Option<[f32; 4]> {
        let offset = self.offset();
        if (pose.map_id, object.instance_id) != (map, instance)
            || !offset.iter().all(|v| v.is_finite())
            || offset[..3].iter().any(|v| v.abs() > BOARDING_REACH_YD)
            || !crate::gameobject::script::visible_in_world(ctx, self.character_guid, self.elevator)
        {
            return None;
        }
        login_pose(pose, offset)
    }

    fn board(self, ctx: &ReducerContext) {
        leave(ctx, self.character_guid);
        arm_carry(ctx, self.elevator);
        ctx.db.game_elevator_passenger().insert(self);
    }
}

pub(crate) fn elevator_on_map(
    ctx: &ReducerContext,
    guid: u64,
    map: u32,
    instance: u64,
) -> Option<(ElevatorPassenger, crate::gameobject::GameObject)> {
    let rider = ctx
        .db
        .game_elevator_passenger()
        .character_guid()
        .find(guid)?;
    let (pose, object) = elevator_pose(ctx, rider.elevator)?;
    rider.destination(ctx, pose, &object, map, instance)?;
    Some((rider, object))
}

fn board_elevator(
    ctx: &ReducerContext,
    mover: &WorldEntity,
    tail: &TransportInfo,
    reported: [f32; 4],
) -> Option<[f32; 4]> {
    let elevator = crate::gameobject::script::server_id(ctx, tail.guid.guid());
    let (pose, object) = elevator_pose(ctx, elevator)?;
    if crate::gameobject::script::client_id_for_type(ctx, &object, true) != tail.guid.guid() {
        return None;
    }
    let rider = ElevatorPassenger {
        character_guid: mover.guid,
        elevator,
        x: tail.position.x,
        y: tail.position.y,
        z: tail.position.z,
        orientation: tail.orientation,
    };
    let world = rider.destination(ctx, pose, &object, mover.map_id, mover.instance_id)?;
    if (world[0] - reported[0]).hypot(world[1] - reported[1]) > BOARDING_REACH_YD
        || (world[2] - reported[2]).abs() > BOARDING_REACH_YD
    {
        return None;
    }
    rider.board(ctx);
    Some(world)
}

// A replacement can reuse the same spawn counter before the next carry tick.
pub(crate) fn remove_elevator(ctx: &ReducerContext, id: u64) {
    let passengers = ctx.db.game_elevator_passenger();
    for row in passengers.by_elevator().filter(id).collect::<Vec<_>>() {
        dismount_elevator(ctx, row.character_guid);
    }
}

pub(crate) fn dismount_elevator(ctx: &ReducerContext, guid: u64) {
    if ctx
        .db
        .game_elevator_passenger()
        .character_guid()
        .delete(guid)
    {
        if let Some(mut unit) = ctx.db.game_world_entity().guid().find(guid) {
            unit.movement_flags &= !ON_TRANSPORT;
            unit.update(ctx);
        }
    }
}

fn carry_elevator(ctx: &ReducerContext, id: u64) {
    let passengers = ctx.db.game_elevator_passenger();
    let riders: Vec<_> = passengers.by_elevator().filter(id).collect();
    let pose = elevator_pose(ctx, id);
    if riders.is_empty() || pose.is_none() {
        ctx.db
            .game_transport_carry_schedule()
            .scheduled_id()
            .delete(id);
    }
    for rider in riders {
        let unit = ctx.db.game_world_entity().guid().find(rider.character_guid);
        if let Some(mut unit) = unit.filter(|u| u.movement_flags & ON_TRANSPORT != 0) {
            if let Some(world) = pose.as_ref().and_then(|(pose, object)| {
                rider.destination(ctx, *pose, object, unit.map_id, unit.instance_id)
            }) {
                carry(ctx, unit, world);
                continue;
            }
            unit.movement_flags &= !ON_TRANSPORT;
            unit.update(ctx);
        }
        passengers.character_guid().delete(rider.character_guid);
    }
}

#[test]
fn elevator_interpolates_flips_y_and_carries_a_stationary_passenger() {
    let node = |time_ms, z| TransportAnimation {
        key: 0,
        entry: 1,
        time_ms,
        x: 0.0,
        y: 2.0,
        z,
    };
    let nodes = [node(0, 0.0), node(1000, 10.0), node(2000, 0.0)];
    let at = |t| {
        Pose {
            map_id: 0,
            position: animated_offset(&nodes, t, [0.0, 0.0, 0.0, 1.0]).unwrap(),
            orientation: 0.0,
        }
        .carry([1.0, 0.0, 1.0, 0.0])
    };
    assert_eq!(at(500), [1.0, -2.0, 6.0, 0.0]);
    assert_eq!(at(1000), [1.0, -2.0, 11.0, 0.0]);
    assert_eq!(at(2500), at(500));
}

/// One imported MO_TRANSPORT route; docs/schema.md defines `period_ms` and `map_id`.
#[table(
    accessor = game_transport,
    public,
    index(accessor = by_map, btree(columns = [map_id]))
)]
pub struct Transport {
    #[primary_key]
    pub entry: u32,
    pub name: String,
    pub display_id: u32,
    pub size: f32,
    pub flags: u32,
    pub taxi_path_id: u32,
    pub move_speed: u32,
    pub accel_rate: u32,
    pub period_ms: u32,
    pub map_id: u32,
    /// One Detour model tile, absent on imports without this display's mesh.
    #[default(None::<Vec<u8>>)]
    pub deck_mesh: Option<Vec<u8>>,
}

#[derive(Clone)]
#[table(
    accessor = game_transport_passenger,
    name = "volatile_game_transport_passenger",
    index(accessor = by_transport, btree(columns = [transport_entry]))
)]
pub struct TransportPassenger {
    #[primary_key]
    pub character_guid: u64,
    pub transport_entry: u32,
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub orientation: f32,
    /// The ship pose at which a server-driven world-space leg is stored.
    #[default(None::<DeckFrame>)]
    pub deck: Option<DeckFrame>,
}

#[derive(Clone, Copy, spacetimedb::SpacetimeType)]
pub struct DeckFrame {
    x: f32,
    y: f32,
    z: f32,
    orientation: f32,
}

impl DeckFrame {
    fn new(pose: Pose) -> Self {
        let [x, y, z] = pose.position;
        Self {
            x,
            y,
            z,
            orientation: pose.orientation,
        }
    }

    fn pose(self, map_id: u32) -> Pose {
        Pose {
            map_id,
            position: [self.x, self.y, self.z],
            orientation: self.orientation,
        }
    }

    fn at_passenger(world: [f32; 4], offset: [f32; 4]) -> Self {
        let orientation = world[3] - offset[3];
        let (sin, cos) = orientation.sin_cos();
        Self {
            x: world[0] - offset[0] * cos + offset[1] * sin,
            y: world[1] - offset[0] * sin - offset[1] * cos,
            z: world[2] - offset[2],
            orientation,
        }
    }
}

/// The seat at the last save. It travels with the Character, outside the live carry index.
#[table(accessor = game_saved_passenger)]
pub struct SavedPassenger {
    #[primary_key]
    pub character_guid: u64,
    pub transport_entry: u32,
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub orientation: f32,
    // A ship entry names one route. A lift entry can have many independent spawns.
    #[default(0u64)]
    pub elevator_guid: u64,
}

#[table(accessor = game_transport_just_boarded, name = "volatile_game_transport_just_boarded")]
pub struct TransportJustBoarded {
    #[primary_key]
    pub character_guid: u64,
}

#[table(
    accessor = game_transport_carry_schedule,
    name = "volatile_game_transport_carry_schedule",
    scheduled(carry_transport_passengers)
)]
pub struct TransportCarrySchedule {
    #[primary_key]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
}

/// The map a route that crosses maps is on now, fired when the Transport next changes map.
#[table(
    accessor = game_transport_crossing,
    scheduled(cross_transport_map),
    index(accessor = by_map, btree(columns = [map_id]))
)]
pub struct TransportCrossing {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
    #[unique]
    pub transport_entry: u32,
    pub map_id: u32,
}

/// The ground a Character walked onto its Transport from, which a refused crossing puts it back
/// on. Boarding again from aboard, after a login, an arrival or a teleport, deletes it.
#[table(accessor = game_transport_boarding, name = "volatile_game_transport_boarding")]
pub struct TransportBoarding {
    #[primary_key]
    pub character_guid: u64,
    pub map_id: u32,
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub orientation: f32,
}

crate::outside_table_catalog!(
    game_transport,
    game_transport_passenger,
    game_saved_passenger,
    game_transport_just_boarded,
    game_transport_carry_schedule,
    game_transport_crossing,
    game_transport_boarding
);

pub(crate) struct Aboard {
    pub(crate) passenger: TransportPassenger,
    pub(crate) from_map_id: u32,
}

crate::character_owned!(delete, fn sweep_delete_game_transport_passenger(ctx, character_guid) {
    ctx.db.game_transport_passenger().character_guid().delete(character_guid);
});
crate::character_owned!(not_transported, fn sweep_transfer_game_transport_passenger());
crate::character_owned!(delete, fn sweep_delete_game_transport_boarding(ctx, character_guid) {
    ctx.db.game_transport_boarding().character_guid().delete(character_guid);
});
crate::character_owned!(not_transported, fn sweep_transfer_game_transport_boarding());

crate::character_owned!(delete, fn sweep_delete_game_saved_passenger(ctx, character_guid) {
    ctx.db.game_saved_passenger().character_guid().delete(character_guid);
});
crate::character_owned!(transfer, fn sweep_transfer_game_saved_passenger(ctx, character_guid, io) {
    table = game_saved_passenger,
    primary_key = character_guid,
});
crate::character_owned!(delete, fn sweep_delete_game_transport_just_boarded(ctx, character_guid) {
    ctx.db.game_transport_just_boarded().character_guid().delete(character_guid);
});
crate::character_owned!(not_transported, fn sweep_transfer_game_transport_just_boarded());

pub(crate) fn guid(entry: u32) -> u64 {
    lyracore_shared::guid::compose(lyracore_shared::guid::MO_TRANSPORT, u64::from(entry))
}

fn entry_of(guid: u64) -> Option<u32> {
    (lyracore_shared::guid::high(guid) == lyracore_shared::guid::MO_TRANSPORT)
        .then(|| u32::try_from(lyracore_shared::guid::low(guid)).ok())
        .flatten()
}

/// Transports run only in the open world, where every Character on their map sees them.
pub(crate) fn visible_on(ctx: &ReducerContext, map_id: u32, instance_id: u64) -> Rc<[u64]> {
    thread_local! {
        static HELD: RefCell<Derived<HashMap<u32, Rc<[u64]>>>> = RefCell::default();
    }
    if instance_id != 0 {
        return Rc::default();
    }
    let load = || transports_on(ctx, map_id);
    let visible = HELD.with_borrow_mut(|held| {
        let maps = held.at(revision(ctx));
        maps.entry(map_id).or_insert_with(load).clone()
    });
    crate::pass::audit("Transports of a map", || visible.clone(), load);
    visible
}

/// Changes with what [`visible_on`] returns for any map.
pub(crate) fn revision(ctx: &ReducerContext) -> Option<u64> {
    let crossings = ctx.db.game_transport_crossing().revision()?;
    Some(ctx.db.game_transport().revision()? + crossings)
}

fn transports_on(ctx: &ReducerContext, map_id: u32) -> Rc<[u64]> {
    let transports = ctx.db.game_transport();
    let mut crossings: BTreeMap<_, _> = ctx
        .db
        .game_transport_crossing()
        .iter()
        .map(|row| (row.transport_entry, row.map_id))
        .collect();
    let mut visible = Vec::new();
    for transport in transports.by_map().filter(map_id) {
        let current = crossings
            .remove(&transport.entry)
            .unwrap_or(transport.map_id);
        if current == map_id {
            visible.push(guid(transport.entry));
        }
    }
    // A Transport whose home map is elsewhere can have crossed onto this one.
    for (entry, current) in crossings {
        if current == map_id && transports.entry().find(entry).is_some() {
            visible.push(guid(entry));
        }
    }
    visible.into()
}

pub(crate) fn current_map(ctx: &ReducerContext, transport: &Transport) -> u32 {
    ctx.db
        .game_transport_crossing()
        .transport_entry()
        .find(transport.entry)
        .map_or(transport.map_id, |crossing| crossing.map_id)
}

pub(crate) fn arm_crossings(ctx: &ReducerContext) {
    let transports: Vec<_> = ctx
        .db
        .game_transport()
        .iter()
        .filter(|transport| {
            ctx.db
                .game_transport_crossing()
                .transport_entry()
                .find(transport.entry)
                .is_none()
        })
        .collect();
    for transport in transports {
        let Some(timetable) = timetable(ctx, &transport) else {
            continue;
        };
        if let Some(crossing) = next_crossing(ctx, &transport, &timetable) {
            let map_id = crossing.map_id;
            ctx.db.game_transport_crossing().insert(crossing);
            crate::aoi::transport_moved(ctx, guid(transport.entry), map_id, []);
        }
    }
}

/// Compute without arming a timer. In particular, scheduling a virtual timestamp
/// has side effects even when the caller discards the row.
fn crossing_plan(
    now: Timestamp,
    transport: &Transport,
    timetable: &Timetable,
) -> Option<(u32, Timestamp)> {
    let us = now.to_micros_since_unix_epoch();
    let progress = path_progress_ms(transport, us.max(0) as u64 / 1000);
    let (wait, _) = timetable.next_map_change(progress)?;
    Some((
        timetable.pose(progress).map_id,
        Timestamp::from_micros_since_unix_epoch(us + i64::from(wait) * 1000),
    ))
}

fn crossing_row(
    ctx: &ReducerContext,
    entry: u32,
    (map_id, due): (u32, Timestamp),
) -> TransportCrossing {
    TransportCrossing {
        scheduled_id: 0,
        scheduled_at: crate::time::schedule_time(ctx, due),
        transport_entry: entry,
        map_id,
    }
}

fn next_crossing(
    ctx: &ReducerContext,
    transport: &Transport,
    timetable: &Timetable,
) -> Option<TransportCrossing> {
    crossing_plan(crate::time::now(ctx), transport, timetable)
        .map(|plan| crossing_row(ctx, transport.entry, plan))
}

fn crossing_key((map, due): (u32, Timestamp)) -> (u32, i64) {
    // The timetable runs in whole milliseconds. The reducer's sub-ms phase
    // survives in the stored deadline and must not churn an unchanged timer.
    (map, due.to_micros_since_unix_epoch() / 1000)
}

/// Only after all routes and their taxi nodes have been replaced, with play
/// stopped. Live map changes belong to cross_transport_map, which carries riders.
pub(crate) fn reconcile_crossings(ctx: &ReducerContext) -> Result<(), String> {
    let crossings = ctx.db.game_transport_crossing();
    let mut pending: std::collections::BTreeMap<_, _> = crossings
        .iter()
        .map(|row| (row.transport_entry, row))
        .collect();
    let now = crate::time::now(ctx);
    let require_empty = |entry: u32| {
        if ctx
            .db
            .game_transport_passenger()
            .by_transport()
            .filter(entry)
            .next()
            .is_some()
        {
            return Err(format!("transport {entry} still has passengers; stop play and disembark riders before replacing routes"));
        }
        Ok(())
    };
    for route in ctx.db.game_transport().iter() {
        let entry = route.entry;
        let timetable = timetable(ctx, &route).ok_or_else(|| {
            format!(
                "transport {entry} has no usable timetable for taxi path {}",
                route.taxi_path_id
            )
        })?;
        let plan = crossing_plan(now, &route, &timetable);
        let old = pending.remove(&entry);
        let unchanged = match (&old, plan) {
            (None, None) => true,
            (Some(row), Some(expected)) => match row.scheduled_at {
                ScheduleAt::Time(at) => {
                    crossing_key((row.map_id, crate::time::scheduled_time(ctx, at)))
                        == crossing_key(expected)
                }
                ScheduleAt::Interval(_) => false,
            },
            _ => false,
        };
        if unchanged {
            continue;
        }
        require_empty(entry)?;
        if let Some(row) = old {
            crossings.scheduled_id().delete(row.scheduled_id);
        }
        let map = if let Some(next) = plan {
            crossings.insert(crossing_row(ctx, entry, next)).map_id
        } else {
            route.map_id
        };
        crate::aoi::transport_moved(ctx, guid(entry), map, []);
    }
    for (entry, row) in pending {
        require_empty(entry)?;
        crossings.scheduled_id().delete(row.scheduled_id);
        crate::aoi::remove_subject(ctx, crate::aoi::TRANSPORT, guid(entry));
    }
    Ok(())
}

#[reducer]
pub fn cross_transport_map(ctx: &ReducerContext, fired: TransportCrossing) {
    if !crate::time::scheduler_authorized(ctx) {
        return;
    }
    let crossings = ctx.db.game_transport_crossing();
    if crossings
        .transport_entry()
        .find(fired.transport_entry)
        .is_none_or(|armed| armed.scheduled_id != fired.scheduled_id)
    {
        return;
    }
    // Fired rows remain until reducer return; delete before inserting the next unique entry.
    crossings.transport_entry().delete(fired.transport_entry);
    let Some(transport) = ctx.db.game_transport().entry().find(fired.transport_entry) else {
        crate::aoi::remove_subject(ctx, crate::aoi::TRANSPORT, guid(fired.transport_entry));
        return;
    };
    let timetable = timetable(ctx, &transport);
    let pose = timetable
        .as_ref()
        .map(|timetable| timetable.pose(path_progress_ms(&transport, crate::time::now_ms(ctx))));
    let next = timetable
        .as_ref()
        .and_then(|timetable| next_crossing(ctx, &transport, timetable));
    let map_id = next.as_ref().map_or(transport.map_id, |next| next.map_id);
    if let Some(next) = next {
        crossings.insert(next);
    }
    if map_id == fired.map_id {
        return;
    }
    let passengers: Vec<_> = ctx
        .db
        .game_transport_passenger()
        .by_transport()
        .filter(transport.entry)
        .collect();
    let mut crossing = Vec::new();
    for passenger in passengers {
        let entity = ctx
            .db
            .game_world_entity()
            .guid()
            .find(passenger.character_guid);
        match (entity, pose) {
            // ShipTransport::TeleportTransport removes creatures. A pet can rejoin its
            // owner on the destination map through the normal pet restaging pass.
            (Some(mut entity), _) if !entity.is_player() => {
                leave(ctx, entity.guid);
                entity.movement_flags &= !ON_TRANSPORT;
                crate::creatures::leg::park(ctx, &entity);
                entity.update(ctx);
            }
            (Some(entity), Some(pose))
                if entity.map_id == fired.map_id && entity.instance_id == 0 =>
            {
                crossing.push((passenger, pose));
            }
            // World entry carries a Passenger still loading the previous map on to this one.
            (None, _) if crate::native::is_world_porting(ctx, passenger.character_guid) => {}
            _ => leave(ctx, passenger.character_guid),
        }
    }
    // Destination observers need the Transport before a sessionless Passenger's CREATE names it.
    crate::aoi::transport_moved(
        ctx,
        guid(transport.entry),
        map_id,
        crossing
            .iter()
            .map(|(passenger, _)| passenger.character_guid),
    );
    for (passenger, pose) in crossing {
        carry_across(ctx, passenger, fired.map_id, pose);
    }
}

fn carry_across(ctx: &ReducerContext, passenger: TransportPassenger, from_map_id: u32, pose: Pose) {
    let world = pose.carry(offset(&passenger));
    let guid = passenger.character_guid;
    if let Some(player) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(guid)
        .filter(|p| p.dead)
    {
        crate::corpse::revive_at(ctx, player, 100);
    }
    let aboard = Aboard {
        passenger,
        from_map_id,
    };
    if let Err(refusal) = crate::world::teleport_aboard(ctx, pose.map_id, world, aboard) {
        spacetimedb::log::warn!("Transport crossing left Passenger {guid} behind: {refusal}");
        if !crate::world::is_too_large(&refusal) {
            return;
        }
        let Some(ground) = ashore(ctx, guid, from_map_id) else {
            spacetimedb::log::error!("Passenger {guid} has no ground on map {from_map_id}");
            return;
        };
        leave(ctx, guid);
        let pose = [ground.x, ground.y, ground.z, ground.o];
        if let Err(refusal) = crate::world::teleport(ctx, guid, ground.map, 0, pose) {
            spacetimedb::log::error!("Passenger {guid} cannot be put ashore: {refusal}");
        }
    }
}

/// The ground on `map_id` a Passenger too large to cross is put back on: where it boarded when that
/// was on `map_id`, otherwise a graveyard of its team on `map_id`.
pub(crate) fn ashore(
    ctx: &ReducerContext,
    character_guid: u64,
    map_id: u32,
) -> Option<crate::graveyard::Graveyard> {
    if let Some(boarding) = ctx
        .db
        .game_transport_boarding()
        .character_guid()
        .find(character_guid)
        .filter(|boarding| boarding.map_id == map_id)
    {
        return Some(crate::graveyard::Graveyard {
            map: boarding.map_id,
            x: boarding.x,
            y: boarding.y,
            z: boarding.z,
            o: boarding.orientation,
        });
    }
    let character = crate::helpers::character_by_guid(ctx, character_guid)?;
    let (x, y) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(character_guid)
        .map_or((character.x, character.y), |entity| {
            let at = crate::world::position(ctx, &entity);
            (at.x, at.y)
        });
    crate::graveyard::team_graveyard_held(ctx, map_id, x, y, character.race, |map| map == map_id)
}

pub(crate) fn find(ctx: &ReducerContext, guid: u64) -> Option<Transport> {
    ctx.db.game_transport().entry().find(entry_of(guid)?)
}

pub(crate) fn pose(ctx: &ReducerContext, transport: &Transport, now_ms: u64) -> Option<Pose> {
    Some(timetable(ctx, transport)?.pose(path_progress_ms(transport, now_ms)))
}

/// The phase within the current cycle; docs/architecture.md explains why it is not an uptime.
pub(crate) fn path_progress_ms(transport: &Transport, now_ms: u64) -> u32 {
    (now_ms % u64::from(transport.period_ms.max(1))) as u32
}

pub(crate) fn timetable(ctx: &ReducerContext, transport: &Transport) -> Option<Timetable> {
    let mut nodes: Vec<_> = ctx
        .db
        .game_taxi_path_node()
        .by_path_id()
        .filter(transport.taxi_path_id)
        .collect();
    nodes.sort_by_key(|node| node.node_index);
    let points: Vec<_> = nodes
        .iter()
        .map(|node| PathPoint {
            map_id: node.map_id,
            position: [node.x, node.y, node.z],
            flags: node.flags,
            delay_ms: u32::try_from(node.delay_ms).unwrap_or(0),
        })
        .collect();
    Timetable::build(
        &points,
        transport.move_speed,
        transport.accel_rate,
        transport.period_ms,
    )
}

/// The position of a mover's previous movement, when the client sent it off any Transport: its
/// flags lack `ON_TRANSPORT` and its clock is not zero. A new entity, after a login or an arrival,
/// and a Passenger the server moved have a zero clock.
pub(crate) fn ground_before(
    previous_flags: u32,
    previous_clock_ms: u32,
    at: [f32; 3],
) -> Option<[f32; 3]> {
    (previous_flags & ON_TRANSPORT == 0 && previous_clock_ms != 0).then_some(at)
}

/// A passenger offset tracks the stored origin. A running spline is carried separately.
fn stored_pose(passenger: &WorldEntity) -> [f32; 4] {
    crate::world::Position::stored(passenger).pose()
}

/// The caller has checked the client position, offset and their sum in valid_movement.
/// Only the first movement chooses a ship. Subsequent movements are relative to that ship.
pub(crate) fn passenger_moved(
    ctx: &ReducerContext,
    mover: &WorldEntity,
    ground: Option<[f32; 3]>,
    transport: Option<&TransportInfo>,
    reported: [f32; 4],
) -> Option<[f32; 4]> {
    if !mover.is_player() {
        return None;
    }
    if let Some(tail) = transport
        .filter(|t| lyracore_shared::guid::high(t.guid.guid()) == lyracore_shared::guid::ELEVATOR)
    {
        return board_elevator(ctx, mover, tail, reported);
    }
    ctx.db
        .game_elevator_passenger()
        .character_guid()
        .delete(mover.guid);
    let passengers = ctx.db.game_transport_passenger();
    let aboard = passengers.character_guid().find(mover.guid);
    let Some(tail) = transport.filter(|_| mover.instance_id == 0) else {
        if aboard.is_some() {
            leave(ctx, mover.guid);
            return Some(reported);
        }
        return None;
    };
    let entry = match &aboard {
        Some(row) => row.transport_entry,
        None => entry_of(tail.guid.guid())?,
    };
    let ship = ctx.db.game_transport().entry().find(entry)?;
    if current_map(ctx, &ship) != mover.map_id {
        return None;
    }
    let pose = pose(ctx, &ship, crate::time::now_ms(ctx))?;
    if pose.map_id != mover.map_id {
        // The crossing reducer owns the transition between maps.
        return aboard.map(|_| stored_pose(mover));
    }
    let passenger = TransportPassenger {
        character_guid: mover.guid,
        transport_entry: entry,
        x: tail.position.x,
        y: tail.position.y,
        z: tail.position.z,
        orientation: tail.orientation,
        deck: None,
    };
    let world = pose.carry(offset(&passenger));
    if aboard.is_some() {
        take_just_boarded(ctx, mover.guid);
        passengers.character_guid().update(passenger);
        return Some(world);
    }
    if (world[0] - reported[0]).hypot(world[1] - reported[1]) > BOARDING_REACH_YD {
        return None;
    }
    reboard(ctx, passenger);
    ctx.db
        .game_transport_just_boarded()
        .insert(TransportJustBoarded {
            character_guid: mover.guid,
        });
    let boardings = ctx.db.game_transport_boarding();
    boardings.character_guid().delete(mover.guid);
    if let Some([x, y, z]) = ground {
        boardings.insert(TransportBoarding {
            character_guid: mover.guid,
            map_id: mover.map_id,
            x,
            y,
            z,
            orientation: crate::world::position(ctx, mover).orientation,
        });
    }
    Some(reported)
}

pub(crate) fn different_transports(ctx: &ReducerContext, follower: u64, target: u64) -> bool {
    let passengers = ctx.db.game_transport_passenger();
    if passengers.count() == 0 {
        return false;
    }
    let entry = |guid| {
        passengers
            .character_guid()
            .find(guid)
            .map(|p| p.transport_entry)
    };
    entry(follower) != entry(target)
}

fn follow_passenger(
    follower: &mut WorldEntity,
    target: [f32; 4],
    aboard: Option<TransportPassenger>,
) -> Option<TransportPassenger> {
    let [x, y, z, orientation] = target;
    follower.place(x, y, z, MoveClock::Unchanged).unexplored();
    follower.turn(orientation);
    follower.leg_ends_ms = 0;
    follower.movement_flags &= !ON_TRANSPORT;
    aboard.map(|passenger| {
        follower.movement_flags |= ON_TRANSPORT;
        TransportPassenger {
            character_guid: follower.guid,
            deck: Some(DeckFrame::at_passenger(target, offset(&passenger))),
            ..passenger
        }
    })
}

/// FollowMovementGenerator switches ships before it tests the distance to its target.
pub(crate) fn transfer_follower(ctx: &ReducerContext, guid: u64, target: u64) {
    let entities = ctx.db.game_world_entity();
    let (Some(mut follower), Some(leader)) =
        (entities.guid().find(guid), entities.guid().find(target))
    else {
        return;
    };
    if follower.is_player()
        || follower.dead
        || follower.instance_id != 0
        || leader.instance_id != 0
        || follower.map_id != leader.map_id
        || crate::spell::charm::possessor_of(ctx, guid).is_some()
        || crate::spell::is_movement_blocked(ctx, guid)
    {
        return;
    }
    let aboard = passenger_on_map(ctx, &leader);
    let at = crate::world::position(ctx, &leader).pose();
    if let Some(row) = follow_passenger(&mut follower, at, aboard) {
        reboard(ctx, row);
    } else {
        leave(ctx, guid);
    }
    crate::creatures::leg::park(ctx, &follower);
    follower.update(ctx);
}

pub(crate) fn take_just_boarded(ctx: &ReducerContext, guid: u64) -> bool {
    ctx.db
        .game_transport_just_boarded()
        .character_guid()
        .delete(guid)
}

fn elevator_seat(ctx: &ReducerContext, guid: u64) -> Option<SavedPassenger> {
    let unit = ctx
        .db
        .game_world_entity()
        .guid()
        .find(guid)
        .filter(|unit| unit.movement_flags & ON_TRANSPORT != 0)?;
    let (rider, object) = elevator_on_map(ctx, guid, unit.map_id, unit.instance_id)?;
    // Only static spawn counters have a stable identity across logouts.
    (lyracore_shared::guid::low(rider.elevator)
        <= u64::from(lyracore_package_delta::OPERATOR_SPAWN_ID_CEIL))
    .then_some(SavedPassenger {
        character_guid: guid,
        transport_entry: object.template_entry,
        elevator_guid: rider.elevator,
        x: rider.x,
        y: rider.y,
        z: rider.z,
        orientation: rider.orientation,
    })
}

/// Makes the saved seat the one the Character has now. The dead have none.
pub(crate) fn save(ctx: &ReducerContext, guid: u64, alive: bool) {
    forget_saved(ctx, guid);
    let seat = match passenger(ctx, guid) {
        _ if !alive => None,
        Some(row) => Some(SavedPassenger {
            character_guid: guid,
            transport_entry: row.transport_entry,
            elevator_guid: 0,
            x: row.x,
            y: row.y,
            z: row.z,
            orientation: row.orientation,
        }),
        None => elevator_seat(ctx, guid),
    };
    if let Some(seat) = seat {
        ctx.db.game_saved_passenger().insert(seat);
    }
}

fn login_pose(pose: Pose, relative: [f32; 4]) -> Option<[f32; 4]> {
    let [x, y, z, o] = pose.carry(relative);
    (relative[..3].iter().all(|v| v.abs() <= 250.0)
        && lyracore_shared::movement_flags::valid_position(x, y, z, o))
    .then_some([x, y, z, o])
}

pub(crate) enum RestoredPassenger {
    Ship(TransportPassenger),
    Elevator(ElevatorPassenger),
}

impl SavedPassenger {
    fn resolve(
        self,
        ctx: &ReducerContext,
        character: &crate::Character,
    ) -> Option<(RestoredPassenger, u32, [f32; 4])> {
        if self.elevator_guid != 0 {
            let (pose, object) = elevator_pose(ctx, self.elevator_guid)?;
            if object.template_entry != self.transport_entry {
                return None;
            }
            let rider = ElevatorPassenger {
                character_guid: character.guid,
                elevator: self.elevator_guid,
                x: self.x,
                y: self.y,
                z: self.z,
                orientation: self.orientation,
            };
            let world = rider.destination(
                ctx,
                pose,
                &object,
                character.map_id,
                character.pending_instance_id,
            )?;
            return Some((RestoredPassenger::Elevator(rider), pose.map_id, world));
        }
        let ship = ctx.db.game_transport().entry().find(self.transport_entry)?;
        let pose = pose(ctx, &ship, crate::time::now_ms(ctx))?;
        let passenger = TransportPassenger {
            character_guid: character.guid,
            transport_entry: self.transport_entry,
            x: self.x,
            y: self.y,
            z: self.z,
            orientation: self.orientation,
            deck: None,
        };
        let world = login_pose(pose, offset(&passenger))?;
        Some((RestoredPassenger::Ship(passenger), pose.map_id, world))
    }
}

/// Resolve before routing a native login, then again on arrival as the carrier keeps moving.
pub(crate) fn restore(
    ctx: &ReducerContext,
    character: &mut crate::character::Character,
) -> Option<RestoredPassenger> {
    let saved = ctx
        .db
        .game_saved_passenger()
        .character_guid()
        .find(character.guid)?;
    if let Some((passenger, map, [x, y, z, o])) = saved.resolve(ctx, character) {
        if matches!(passenger, RestoredPassenger::Ship(_)) {
            character.pending_instance_id = 0;
        }
        character.map_id = map;
        character.x = x;
        character.y = y;
        character.z = z;
        character.orientation = o;
        character.zone_id = crate::terrain::zone_id_at_height(ctx, map, x, y, z).unwrap_or(0);
        Some(passenger)
    } else {
        character.pending_instance_id = 0;
        character.map_id = character.home_map;
        character.x = character.home_x;
        character.y = character.home_y;
        character.z = character.home_z;
        character.orientation = 0.0;
        character.zone_id = character.home_zone;
        None
    }
}

pub(crate) fn forget_saved(ctx: &ReducerContext, guid: u64) {
    ctx.db.game_saved_passenger().character_guid().delete(guid);
}

pub(crate) fn resume(ctx: &ReducerContext, character: &mut crate::character::Character) {
    let Some(passenger) = restore(ctx, character) else {
        forget_saved(ctx, character.guid);
        return;
    };
    ctx.db
        .game_transport_boarding()
        .character_guid()
        .delete(character.guid);
    match passenger {
        RestoredPassenger::Ship(row) => reboard(ctx, row),
        RestoredPassenger::Elevator(row) => row.board(ctx),
    }
}

pub(crate) fn leave(ctx: &ReducerContext, character_guid: u64) {
    ctx.db
        .game_elevator_passenger()
        .character_guid()
        .delete(character_guid);
    if ctx
        .db
        .game_transport_passenger()
        .character_guid()
        .delete(character_guid)
    {
        take_just_boarded(ctx, character_guid);
    }
}

/// Gives up the seat and its save, which world entry would prefer to any other place.
pub(crate) fn disembark(ctx: &ReducerContext, character_guid: u64) {
    leave(ctx, character_guid);
    forget_saved(ctx, character_guid);
}

/// Carries a Passenger whose world port ended on a map its Transport has since left.
pub(crate) fn rejoin(ctx: &ReducerContext, character_guid: u64) {
    let Some(passenger) = passenger(ctx, character_guid) else {
        return;
    };
    let entity = ctx.db.game_world_entity().guid().find(character_guid);
    let transport = ctx
        .db
        .game_transport()
        .entry()
        .find(passenger.transport_entry);
    let target = transport.as_ref().and_then(|transport| {
        Some((
            current_map(ctx, transport),
            pose(ctx, transport, crate::time::now_ms(ctx))?,
        ))
    });
    // During a pending crossing the client already holds a self CREATE without the Transport.
    match (entity, target) {
        (Some(entity), Some((map_id, pose)))
            if entity.instance_id == 0 && entity.map_id != map_id && pose.map_id == map_id =>
        {
            carry_across(ctx, passenger, entity.map_id, pose);
        }
        _ => leave(ctx, character_guid),
    }
}

pub(crate) fn reboard(ctx: &ReducerContext, passenger: TransportPassenger) {
    leave(ctx, passenger.character_guid);
    let scheduled_id = u64::from(passenger.transport_entry);
    arm_carry(ctx, scheduled_id);
    ctx.db.game_transport_passenger().insert(passenger);
}

fn arm_carry(ctx: &ReducerContext, scheduled_id: u64) {
    let schedules = ctx.db.game_transport_carry_schedule();
    if schedules.scheduled_id().find(scheduled_id).is_none() {
        schedules.insert(TransportCarrySchedule {
            scheduled_id,
            scheduled_at: crate::time::schedule_interval(
                ctx,
                TimeDuration::from_micros(CARRY_TICK_MICROS),
            ),
        });
    }
}

pub(crate) fn passenger(ctx: &ReducerContext, character_guid: u64) -> Option<TransportPassenger> {
    ctx.db
        .game_transport_passenger()
        .character_guid()
        .find(character_guid)
}

pub(crate) fn passenger_on_map(
    ctx: &ReducerContext,
    entity: &WorldEntity,
) -> Option<TransportPassenger> {
    let row = passenger(ctx, entity.guid)?;
    let ship = ctx.db.game_transport().entry().find(row.transport_entry)?;
    (entity.instance_id == 0 && current_map(ctx, &ship) == entity.map_id).then_some(row)
}

#[reducer]
pub fn carry_transport_passengers(ctx: &ReducerContext, schedule: TransportCarrySchedule) {
    if !crate::time::scheduler_authorized(ctx) {
        return;
    }
    if lyracore_shared::guid::is_gameobject(schedule.scheduled_id) {
        carry_elevator(ctx, schedule.scheduled_id);
        return;
    }
    let passengers: Vec<_> = u32::try_from(schedule.scheduled_id)
        .map(|entry| {
            ctx.db
                .game_transport_passenger()
                .by_transport()
                .filter(entry)
                .collect()
        })
        .unwrap_or_default();
    let transport = u32::try_from(schedule.scheduled_id)
        .ok()
        .and_then(|entry| ctx.db.game_transport().entry().find(entry));
    let pose = transport.as_ref().and_then(|transport| {
        Some((
            current_map(ctx, transport),
            pose(ctx, transport, crate::time::now_ms(ctx))?,
        ))
    });
    let Some((map_id, pose)) = pose.filter(|_| !passengers.is_empty()) else {
        ctx.db
            .game_transport_carry_schedule()
            .scheduled_id()
            .delete(schedule.scheduled_id);
        for passenger in passengers {
            leave(ctx, passenger.character_guid);
        }
        return;
    };
    for passenger in passengers {
        let entity = ctx
            .db
            .game_world_entity()
            .guid()
            .find(passenger.character_guid);
        match entity {
            Some(entity) if entity.map_id == map_id && entity.instance_id == 0 => {
                // A pose on the next map waits for its crossing to carry the Passenger there.
                if pose.map_id == map_id {
                    let world = pose.carry(offset(&passenger));
                    if let Some(deck) = passenger.deck {
                        if let Some(leg) = ctx.db.game_creature_spline().guid().find(entity.guid) {
                            leg.carry(ctx, deck.pose(map_id), pose);
                        }
                        ctx.db.game_transport_passenger().character_guid().update(
                            TransportPassenger {
                                deck: Some(DeckFrame::new(pose)),
                                ..passenger
                            },
                        );
                    }
                    carry(ctx, entity, world);
                }
            }
            None if crate::native::is_world_porting(ctx, passenger.character_guid) => {}
            _ => leave(ctx, passenger.character_guid),
        }
    }
}

/// Client-driven riders supply offsets with each movement instead of saving a deck frame.
pub(crate) fn passenger_frame(ctx: &ReducerContext, unit: &WorldEntity) -> Option<Pose> {
    let row = passenger_on_map(ctx, unit)?;
    let frame = row.deck.unwrap_or_else(|| {
        let at = crate::world::position(ctx, unit);
        DeckFrame::at_passenger([at.x, at.y, at.z, at.orientation], offset(&row))
    });
    Some(frame.pose(unit.map_id))
}

/// A confused passenger starts walking in the frame of its last stored position.
pub(crate) fn control_deck(ctx: &ReducerContext, mover: &WorldEntity) -> Option<(u64, Pose)> {
    let mut row = passenger(ctx, mover.guid)?;
    let carrier = guid(row.transport_entry);
    let deck = match row.deck {
        Some(deck) => deck,
        None => {
            let deck = DeckFrame::at_passenger(stored_pose(mover), offset(&row));
            row.deck = Some(deck);
            ctx.db
                .game_transport_passenger()
                .character_guid()
                .update(row);
            deck
        }
    };
    Some((carrier, deck.pose(mover.map_id)))
}

pub(crate) fn creature_deck(ctx: &ReducerContext, mover: u64, map_id: u32) -> Option<(u64, Pose)> {
    let row = passenger(ctx, mover)?;
    Some((guid(row.transport_entry), row.deck?.pose(map_id)))
}

/// Creature AI writes world coordinates. Keep its offset in step with a landing or turn
/// so the next ship update carries the new position instead of the boarding point.
pub(crate) fn creature_moved(ctx: &ReducerContext, entity: &WorldEntity) {
    let Some(mut row) = passenger(ctx, entity.guid) else {
        return;
    };
    let Some(frame) = row.deck else { return };
    let deck = frame.pose(entity.map_id);
    let world = stored_pose(entity);
    if deck.carry(offset(&row)) == world {
        return;
    }
    [row.x, row.y, row.z, row.orientation] = deck.relative(world);
    ctx.db
        .game_transport_passenger()
        .character_guid()
        .update(row);
}

fn offset(passenger: &TransportPassenger) -> [f32; 4] {
    [passenger.x, passenger.y, passenger.z, passenger.orientation]
}

fn carry(ctx: &ReducerContext, mut entity: WorldEntity, [x, y, z, orientation]: [f32; 4]) {
    let [old_x, old_y, old_z, _] = stored_pose(&entity);
    let relocated = (old_x, old_y, old_z) != (x, y, z);
    entity.turn(orientation);
    entity
        .place(x, y, z, MoveClock::Unchanged)
        .explore(ctx, &mut entity, relocated);
    entity.update(ctx);
}

#[cfg(test)]
mod boarding_tests {
    use super::{ground_before, login_pose, Pose, ON_TRANSPORT};

    #[test]
    fn a_follower_boards_at_the_targets_offset_and_lands_with_it_ashore() {
        let guid = lyracore_shared::guid::creature(101, 8);
        let mut follower = crate::helpers::tests::entity(guid, 0, 0, 0, 0);
        let rider = super::TransportPassenger {
            character_guid: 7,
            transport_entry: 42,
            x: -1.0,
            y: 2.0,
            z: 3.0,
            orientation: 0.5,
            deck: None,
        };
        let at = [35.0, -45.0, 8.0, 1.0];
        let deck = super::follow_passenger(&mut follower, at, Some(rider.clone())).unwrap();
        assert_eq!(deck.character_guid, guid);
        assert_eq!(deck.transport_entry, rider.transport_entry);
        assert_eq!(super::offset(&deck), super::offset(&rider));
        assert_ne!(follower.movement_flags & ON_TRANSPORT, 0);
        assert_eq!(super::stored_pose(&follower), at);
        let pier = [37.0, -38.0, 6.0, 0.0];
        assert!(super::follow_passenger(&mut follower, pier, None).is_none());
        assert_eq!(follower.movement_flags & ON_TRANSPORT, 0);
        assert_eq!(super::stored_pose(&follower), pier);
    }

    #[test]
    fn login_checks_saved_offsets_and_the_carried_world_position() {
        let ship = Pose {
            map_id: 1,
            position: [16900.0, 100.0, 30.0],
            orientation: 0.0,
        };
        assert_eq!(
            login_pose(ship, [-250.0, 250.0, 250.0, 0.5]),
            Some([16650.0, 350.0, 280.0, 0.5])
        );
        assert_eq!(login_pose(ship, [-251.0, 0.0, 0.0, 0.0]), None);
        assert_eq!(login_pose(ship, [250.0, 0.0, 0.0, 0.0]), None);
        assert_eq!(login_pose(ship, [0.0, 0.0, 0.0, f32::NAN]), None);
    }

    #[test]
    fn only_a_client_movement_off_a_transport_is_ground() {
        let at = [7020.0, 7000.0, 0.0];
        assert_eq!(
            ground_before(0, 9_000, at),
            Some(at),
            "walked on from the pier"
        );
        assert_eq!(
            ground_before(ON_TRANSPORT, 9_000, at),
            None,
            "already aboard, as after a crossing within this Shard"
        );
        assert_eq!(
            ground_before(0, 0, at),
            None,
            "a new entity after a login or an arrival aboard, or a Passenger the server moved"
        );
    }
}
