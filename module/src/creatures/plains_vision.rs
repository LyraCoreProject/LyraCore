//! Mulgore's playerless escort. Only an active Vision schedules movement.
use super::{leg::ScriptedMove, tick::game_creature_spline};
use crate::game_world_entity;
use spacetimedb::{reducer, table, ReducerContext, ScheduleAt, Table, TimeDuration};

pub(crate) const ENTRY: u32 = 2983;

// script_waypoint 2983, indexed by pointid, with the wait after arrival.
const PATH: [((f32, f32, f32), u32); 19] = [
    ((-2237.22, -402.207, -9.42413), 10000),
    ((-2177.19, -454.185, -5.91219), 0),
    ((-2122.69, -446.433, -9.26146), 0),
    ((-2102.45, -423.9, -5.37892), 0),
    ((-2052.26, -354.836, -5.33621), 0),
    ((-2030.62, -315.119, -9.38673), 0),
    ((-2002.57, -247.985, -10.8341), 0),
    ((-1946.97, -155.28, -11.3127), 0),
    ((-1894.82, -90.1517, -11.3003), 0),
    ((-1828.63, -30.0814, -11.9404), 0),
    ((-1796.66, 26.3394, -3.18109), 0),
    ((-1742.18, 113.846, -3.63277), 0),
    ((-1641.27, 185.452, 1.49467), 0),
    ((-1565.87, 246.907, 5.7669), 0),
    ((-1550.53, 270.841, 16.5373), 0),
    ((-1536.88, 315.944, 49.0035), 0),
    ((-1528.78, 327.115, 59.4182), 0),
    ((-1520.91, 337.194, 63.8113), 0),
    ((-1516.17, 350.146, 62.5674), 5000),
];

#[table(
    accessor = game_plains_vision,
    name = "volatile_game_plains_vision",
    scheduled(advance_plains_vision),
)]
pub struct PlainsVision {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
    #[unique]
    pub actor: u64,
    pub life: u64,
    pub point: u8,
}
crate::outside_table_catalog!(game_plains_vision);

fn schedule(ctx: &ReducerContext, actor: u64, life: u64, point: u8, delay_ms: u64) {
    let at = crate::time::now(ctx) + TimeDuration::from_micros(delay_ms as i64 * 1000);
    ctx.db.game_plains_vision().insert(PlainsVision {
        scheduled_id: 0,
        scheduled_at: crate::time::schedule_time(ctx, at),
        actor,
        life,
        point,
    });
}

pub(super) fn start(ctx: &ReducerContext, actor: u64) {
    ctx.db.game_plains_vision().actor().delete(actor);
    schedule(
        ctx,
        actor,
        super::current_life_seq(ctx, actor),
        0,
        wait_before(0),
    );
}

// npc_escortAI keeps a nonzero timer even at a passing point.
fn wait_before(point: u8) -> u64 {
    match point {
        0 => 2500,
        _ => u64::from(PATH[usize::from(point - 1)].1) + 1,
    }
}

fn walk(point: u8) -> Option<ScriptedMove> {
    let &(to, _) = PATH.get(usize::from(point))?;
    Some(ScriptedMove {
        to,
        run: false,
        travel_ms: 0,
        pathfinding: true,
        inform_point: None,
    })
}

#[reducer]
pub fn advance_plains_vision(ctx: &ReducerContext, row: PlainsVision) {
    if !crate::time::scheduler_authorized(ctx)
        || !ctx
            .db
            .game_plains_vision()
            .scheduled_id()
            .delete(row.scheduled_id)
    {
        return;
    }
    let Some(unit) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(row.actor)
        .filter(|unit| {
            unit.entry == ENTRY && !unit.dead && super::current_life_seq(ctx, unit.guid) == row.life
        })
    else {
        return;
    };
    let resume = |delay| schedule(ctx, row.actor, row.life, row.point, delay);
    if unit.in_combat() || super::eventai::movement::returning_home(ctx, row.actor) {
        resume(1000);
        return;
    }
    let Some(movement) = walk(row.point) else {
        super::despawn_creature_entity(ctx, row.actor);
        return;
    };
    let now = crate::time::now_micros(ctx);
    let splines = ctx.db.game_creature_spline();
    let mut leg = splines.guid().find(row.actor);
    if !crate::world::leg_in_flight(&unit, leg.as_ref(), now) {
        let at = crate::world::position_on_leg(&unit, leg.as_ref(), now);
        if (at.x - movement.to.0).hypot(at.y - movement.to.1) <= 0.5 {
            let next = row.point + 1;
            schedule(ctx, row.actor, row.life, next, wait_before(next));
            return;
        }
        if let Err(error) = movement.start(ctx, row.actor) {
            spacetimedb::log::warn!("Plains Vision waypoint {}: {error}", row.point);
        }
        leg = splines.guid().find(row.actor);
    }
    // Wake at landing. A stopped or interrupted walk retries the same point.
    let remaining = leg.map_or(0, |leg| {
        (leg.start_micros + u64::from(leg.dur_ms) * 1000).saturating_sub(now)
    });
    resume(if remaining == 0 {
        1000
    } else {
        remaining.div_ceil(1000)
    });
}

#[test]
fn plains_vision_walks_once_with_waits_at_both_ends() {
    assert_eq!(walk(0).unwrap().to, (-2237.22, -402.207, -9.42413));
    assert_eq!(walk(18).unwrap().to, (-1516.17, 350.146, 62.5674));
    assert_eq!(wait_before(0), 2500);
    for point in 0..19 {
        let leg = walk(point).unwrap();
        assert!(!leg.run && leg.pathfinding);
        assert_eq!(
            wait_before(point + 1),
            match point {
                0 => 10001,
                18 => 5001,
                _ => 1,
            }
        );
    }
    assert!(walk(19).is_none());
}
