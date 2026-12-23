//! J'eevee (world/npc_j_eevee.cpp). Only an imp on one of the two
//! dungeon maps needs a timer. Travel time is separate from the wait at a stop.
use super::{
    eventai::{mobility::game_creature_ai_summon_origin, movement},
    leg::{self, ScriptedMove},
    rest::play_emote,
    tick::game_creature_spline,
};
use crate::{
    encounter::dungeons::dialogue,
    game_world_entity,
    helpers::in_same_partition,
    quest,
    spell::{self, CastRequest, CreatureSpellCasterAdmission},
    time, world, WorldEntity,
};
use spacetimedb::{reducer, table, ReducerContext, ScheduleAt, SpacetimeType, Table, TimeDuration};

pub(super) const ENTRY: u32 = 14500;
const DIRE_MAUL: u32 = 429;
const SCHOLOMANCE: u32 = 289;
const RITUAL_DELAY: u32 = 3500;
const SUMMON_OBJECT: u32 = 23140;
const TELEPORT: u32 = 7791;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Arrival {
    Face,
    Summon,
    Attack,
    Teleport,
}

struct Stop {
    to: (f32, f32, f32),
    facing: f32,
    wait_ms: u32,
    arrival: Arrival,
}

// Index zero is the first destination (MovePoint 1). The spawn is determined
// by the summon, and the constructors set their own initial delays.
#[allow(clippy::excessive_precision)]
fn route(map: u32) -> Option<(u32, &'static [Stop])> {
    use Arrival::*;
    const fn stop(to: (f32, f32, f32), facing: f32, wait_ms: u32, arrival: Arrival) -> Stop {
        Stop {
            to,
            facing,
            wait_ms,
            arrival,
        }
    }
    const RITUAL: &[Stop] = &[
        stop((-27.768442, 812.457703, -29.535814), 6.258483, 4000, Summon),
        stop((-45.293509, 822.046747, -29.535671), 2.211563, 3000, Summon),
        stop((-44.074763, 802.921135, -29.535734), 4.357706, 3000, Summon),
        stop(
            (-38.939999, 812.849976, -29.530002),
            4.890318,
            4000,
            Teleport,
        ),
    ];
    const LAB: &[Stop] = &[
        stop((38.123325, 159.745956, 83.545631), 1.587492, 300, Face),
        stop((36.478260, 160.530975, 83.545631), 3.179874, 4000, Attack),
        stop((38.123325, 159.745956, 83.545631), 5.250862, 100, Face),
        stop((41.213757, 155.202774, 83.545631), 0.098650, 50, Face),
        stop((45.890804, 155.115601, 83.545631), 0.018146, 50, Face),
        stop((46.639896, 160.362015, 83.545631), 2.549089, 50, Face),
        stop((44.227440, 160.631088, 83.545631), 2.549089, 4000, Attack),
        stop((46.639896, 160.362015, 83.545631), 5.250862, 300, Face),
        stop((46.425823, 154.547577, 83.645631), 3.108989, 50, Face),
        stop((34.415833, 154.561859, 83.645631), 3.140403, 50, Face),
        stop((28.838001, 160.411469, 83.645631), 2.378568, 100, Face),
        stop((33.201927, 160.234833, 83.645624), 6.242730, 4000, Attack),
        stop((33.201927, 160.234833, 83.645624), 6.242730, 2000, Teleport),
    ];
    match map {
        DIRE_MAUL => Some((RITUAL_DELAY, RITUAL)),
        SCHOLOMANCE => Some((4000, LAB)),
        _ => None,
    }
}

fn departure(map: u32, point: u8) -> Option<u32> {
    match (map, point) {
        (DIRE_MAUL, 0..=2) => Some(9702 + u32::from(point)),
        (SCHOLOMANCE, 0) => Some(9769),
        (SCHOLOMANCE, 3) => Some(9770),
        (SCHOLOMANCE, 8) => Some(9771),
        (SCHOLOMANCE, 12) => Some(9742),
        _ => None,
    }
}

fn credit(map: u32, point: u8, player: u64) -> Option<u64> {
    (map == SCHOLOMANCE && point == 12 && player != 0).then_some(player)
}

#[derive(SpacetimeType, Clone, Copy)]
pub enum JeeveeStep {
    Depart,
    Travel,
    Repeat(u8),
}

#[table(accessor = game_jeevee, name = "volatile_game_jeevee", scheduled(advance_jeevee))]
pub struct Jeevee {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
    #[unique]
    pub actor: u64,
    pub life: u64,
    pub player: u64,
    pub point: u8,
    pub step: JeeveeStep,
}
crate::outside_table_catalog!(game_jeevee);

fn after(ctx: &ReducerContext, ms: u32) -> ScheduleAt {
    time::schedule_time(
        ctx,
        time::now(ctx) + TimeDuration::from_micros(i64::from(ms) * 1000),
    )
}

fn player_here(ctx: &ReducerContext, unit: &WorldEntity, guid: u64) -> Option<WorldEntity> {
    ctx.db
        .game_world_entity()
        .guid()
        .find(guid)
        .filter(|p| p.is_player() && in_same_partition(p, unit.map_id, unit.instance_id))
}

pub(super) fn on_spawn(ctx: &ReducerContext, unit: &WorldEntity) {
    if unit.entry != ENTRY {
        return;
    }
    let Some((delay, _)) = route(unit.map_id) else {
        return;
    };
    let player = ctx
        .db
        .game_creature_ai_summon_origin()
        .creature_guid()
        .find(unit.guid)
        .map_or(0, |origin| origin.summoner_guid);
    if unit.map_id == SCHOLOMANCE {
        if let Some(owner) = player_here(ctx, unit, player) {
            let _ = play_emote(ctx, owner, 16, 0);
        }
    } else if player_here(ctx, unit, player).is_some() {
        dialogue::say_by_guid(ctx, unit.guid, 9705);
    }
    let timers = ctx.db.game_jeevee();
    timers.actor().delete(unit.guid);
    timers.insert(Jeevee {
        scheduled_id: 0,
        scheduled_at: after(ctx, delay),
        actor: unit.guid,
        life: super::current_life_seq(ctx, unit.guid),
        player,
        point: 0,
        step: JeeveeStep::Depart,
    });
}

// The pedestal summons the imp, then assigns the player for his farewell.
pub(crate) fn released(ctx: &ReducerContext, actor: u64, player: u64) {
    let timers = ctx.db.game_jeevee();
    if let Some(mut row) = timers.actor().find(actor) {
        row.player = player;
        timers.scheduled_id().update(row);
        dialogue::say_by_guid(ctx, actor, 9705);
    }
}

// Scholomance's Reset deliberately preserves progress.
pub(crate) fn reset(ctx: &ReducerContext, unit: &WorldEntity) {
    if unit.entry == ENTRY && unit.map_id == DIRE_MAUL && !unit.dead {
        let timers = ctx.db.game_jeevee();
        if let Some(mut row) = timers.actor().find(unit.guid) {
            row.point = 0;
            row.step = JeeveeStep::Depart;
            row.scheduled_at = after(ctx, RITUAL_DELAY);
            timers.scheduled_id().update(row);
        }
    }
}

fn travel(ctx: &ReducerContext, unit: &WorldEntity, point: u8, stop: &Stop) -> Option<u32> {
    let splines = ctx.db.game_creature_spline();
    let now = time::now_micros(ctx);
    let spline = splines.guid().find(unit.guid);
    if world::leg_in_flight(unit, spline.as_ref(), now) {
        let leg = spline?;
        return Some(
            (leg.start_micros + u64::from(leg.dur_ms) * 1000)
                .saturating_sub(now)
                .div_ceil(1000)
                .max(1) as u32,
        );
    }
    let at = world::position_on_leg(unit, spline.as_ref(), now);
    if (at.x - stop.to.0).hypot(at.y - stop.to.1) <= 0.5 {
        return None;
    }
    let movement = ScriptedMove {
        to: stop.to,
        run: unit.map_id == SCHOLOMANCE && (9..=11).contains(&point),
        travel_ms: 0,
        pathfinding: true,
        inform_point: None,
    };
    if let Err(error) = movement.start(ctx, unit.guid) {
        spacetimedb::log::warn!("J'eevee point {point}: {error}");
        return Some(1000);
    }
    Some(
        splines
            .guid()
            .find(unit.guid)
            .map_or(1000, |leg| leg.dur_ms.max(1)),
    )
}

fn arrive(ctx: &ReducerContext, mut unit: WorldEntity, row: &mut Jeevee, stop: &Stop) -> u32 {
    leg::face(ctx, &mut unit, stop.facing);
    let unit = unit.update(ctx);
    let actor = unit.guid;
    let level = unit.level as u8;
    row.step = JeeveeStep::Depart;
    match stop.arrival {
        Arrival::Face => {}
        Arrival::Summon => {
            let request = CastRequest::new(actor, SUMMON_OBJECT, level, actor);
            if let Err(error) =
                spell::begin_cast(ctx, &request, CreatureSpellCasterAdmission::Living)
            {
                spacetimedb::log::warn!("J'eevee object cast: {error}");
            }
        }
        Arrival::Attack => {
            let _ = play_emote(ctx, unit, 35, 0);
            // The initial attack and the repeats share the four-second wait.
            row.step = JeeveeStep::Repeat((stop.wait_ms / 1000 - 1) as u8);
            return 1000;
        }
        Arrival::Teleport => {
            if unit.map_id == DIRE_MAUL && player_here(ctx, &unit, row.player).is_some() {
                dialogue::say_to(ctx, unit, 9706, row.player);
            }
            if let Err(error) = spell::cast_triggered(ctx, actor, TELEPORT, level, actor) {
                spacetimedb::log::warn!("J'eevee teleport: {error}");
            }
        }
    }
    stop.wait_ms
}

#[reducer]
pub fn advance_jeevee(ctx: &ReducerContext, row: Jeevee) {
    if !time::scheduler_authorized(ctx) {
        return;
    }
    let mut row = row;
    let timers = ctx.db.game_jeevee();
    if !timers.scheduled_id().delete(row.scheduled_id) {
        return;
    }
    let Some(unit) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(row.actor)
        .filter(|unit| {
            unit.entry == ENTRY && !unit.dead && super::current_life_seq(ctx, row.actor) == row.life
        })
    else {
        return;
    };
    let Some((_, path)) = route(unit.map_id) else {
        return;
    };
    let delay = if unit.in_combat() || movement::returning_home(ctx, unit.guid) {
        1000
    } else if let JeeveeStep::Repeat(left) = row.step {
        let _ = play_emote(ctx, unit, 35, 0);
        row.step = if left == 1 {
            JeeveeStep::Depart
        } else {
            JeeveeStep::Repeat(left - 1)
        };
        1000
    } else {
        if matches!(row.step, JeeveeStep::Depart) {
            if usize::from(row.point) == path.len() {
                super::despawn_creature_entity(ctx, unit.guid);
                return;
            }
            if let Some(line) = departure(unit.map_id, row.point) {
                dialogue::say_by_guid(ctx, unit.guid, line);
            }
            if let Some(player) = credit(unit.map_id, row.point, row.player)
                .filter(|&guid| player_here(ctx, &unit, guid).is_some())
            {
                quest::credit_kill(ctx, player, ENTRY, unit.guid);
            }
            row.point += 1;
            row.step = JeeveeStep::Travel;
        }
        let stop = &path[usize::from(row.point - 1)];
        travel(ctx, &unit, row.point, stop).unwrap_or_else(|| arrive(ctx, unit, &mut row, stop))
    };
    row.scheduled_id = 0;
    row.scheduled_at = after(ctx, delay);
    timers.insert(row);
}

#[test]
fn dire_maul_casts_at_three_stops_then_teleports_without_credit() {
    let (delay, path) = route(429).unwrap();
    assert_eq!(delay, 3500);
    assert_eq!(
        path.iter().map(|s| s.arrival).collect::<Vec<_>>(),
        [
            Arrival::Summon,
            Arrival::Summon,
            Arrival::Summon,
            Arrival::Teleport
        ]
    );
    assert_eq!((SUMMON_OBJECT, TELEPORT), (23140, 7791));
    assert_eq!(
        (0..4).filter_map(|p| departure(429, p)).collect::<Vec<_>>(),
        [9702, 9703, 9704]
    );
    assert!((0..=13).all(|p| credit(429, p, 42).is_none()));
    assert!(route(0).is_none());
}

#[test]
fn scholomance_credits_only_the_summoner_on_departure_from_the_last_workbench() {
    let (delay, path) = route(289).unwrap();
    assert_eq!((delay, path.len()), (4000, 13));
    let workbenches: Vec<_> = path
        .iter()
        .enumerate()
        .filter(|(_, s)| s.arrival == Arrival::Attack)
        .map(|(i, s)| (i + 1, s.wait_ms))
        .collect();
    assert_eq!(workbenches, [(2, 4000), (7, 4000), (12, 4000)]);
    assert_eq!(
        (0..=13)
            .filter_map(|p| departure(289, p).map(|id| (p, id)))
            .collect::<Vec<_>>(),
        [(0, 9769), (3, 9770), (8, 9771), (12, 9742)]
    );
    assert_eq!(
        (0..=13)
            .filter_map(|p| credit(289, p, 42).map(|id| (p, id)))
            .collect::<Vec<_>>(),
        [(12, 42)]
    );
    assert_eq!(credit(289, 12, 0), None);
    assert_eq!(path[11].to, path[12].to);
    assert_eq!(
        (path[12].arrival, path[12].wait_ms),
        (Arrival::Teleport, 2000)
    );
    assert!(path.iter().all(|s| s.arrival != Arrival::Summon));
}
