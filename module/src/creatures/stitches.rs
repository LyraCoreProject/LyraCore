//! duskwood.cpp — Sirra Von'Indi and Stitches' unaccompanied walk to Darkshire.
use super::{
    eventai::{
        self,
        mobility::{self, SummonDespawn},
        movement, HomePose, HomePosition, IdleMovementIntent, MovementOperation,
        RandomMovementIntent,
    },
    leg::ScriptedMove,
    place_temporary_summon,
    tick::game_creature_spline,
    SummonLocation,
};
use crate::{game_world_entity, time};
use spacetimedb::{reducer, table, ReducerContext, ScheduleAt, Table, TimeDuration};

// script_waypoint 412, indexed by point ID. Only point zero has a wait.
const ROUTE: [(f32, f32, f32); 66] = [
    (-10277.6, 54.27, 42.2),
    (-10301.3, 61.2281, 41.6227),
    (-10303.0, 90.1979, 37.9904),
    (-10339.0, 117.446, 29.0969),
    (-10351.5, 123.068, 30.4421),
    (-10370.2, 150.839, 35.2507),
    (-10388.7, 203.77, 33.8711),
    (-10420.9, 226.142, 33.7127),
    (-10453.4, 242.73, 31.3118),
    (-10491.1, 281.42, 32.1841),
    (-10536.2, 295.187, 30.9005),
    (-10625.6, 293.057, 33.9319),
    (-10635.4, 288.561, 36.2511),
    (-10651.6, 274.232, 39.925),
    (-10664.9, 270.728, 40.4314),
    (-10687.9, 283.994, 40.3164),
    (-10701.6, 284.716, 40.3482),
    (-10727.9, 281.341, 41.5488),
    (-10735.3, 284.107, 40.7814),
    (-10750.9, 301.799, 39.2853),
    (-10765.3, 310.253, 36.9858),
    (-10795.7, 308.84, 32.6619),
    (-10802.5, 301.769, 31.3551),
    (-10804.2, 282.183, 30.6729),
    (-10787.7, 202.287, 30.2021),
    (-10755.3, 137.25, 29.0085),
    (-10750.8, 120.197, 28.5755),
    (-10754.1, 71.1714, 29.1834),
    (-10783.5, -4.87522, 30.1126),
    (-10810.1, -93.3187, 29.072),
    (-10835.3, -164.599, 33.8591),
    (-10850.0, -219.687, 38.0445),
    (-10863.3, -282.047, 38.1141),
    (-10867.7, -298.216, 37.8923),
    (-10901.5, -373.583, 39.92),
    (-10905.3, -423.588, 42.1482),
    (-10909.5, -499.136, 51.2137),
    (-10912.0, -520.589, 53.2373),
    (-10919.5, -547.104, 53.9189),
    (-10930.1, -571.311, 54.14),
    (-10948.6, -595.613, 55.0908),
    (-10955.0, -609.983, 55.2477),
    (-10957.9, -637.303, 55.182),
    (-10954.8, -650.701, 55.4006),
    (-10927.5, -687.849, 55.4896),
    (-10908.5, -724.489, 54.7121),
    (-10890.9, -746.88, 55.4449),
    (-10844.5, -796.238, 56.1618),
    (-10828.0, -828.656, 55.5704),
    (-10814.2, -856.816, 55.9057),
    (-10798.1, -911.533, 55.946),
    (-10795.3, -924.007, 55.7429),
    (-10798.2, -945.427, 56.5852),
    (-10807.3, -970.333, 56.2262),
    (-10804.6, -1033.15, 46.6068),
    (-10803.3, -1043.84, 44.6945),
    (-10786.5, -1081.55, 36.1924),
    (-10777.6, -1115.75, 29.8918),
    (-10760.7, -1142.26, 26.9919),
    (-10705.8, -1180.28, 26.4369),
    (-10678.3, -1190.96, 27.3871),
    (-10658.8, -1193.38, 28.4673),
    (-10618.9, -1182.64, 28.586),
    (-10593.9, -1177.6, 28.3581),
    (-10573.9, -1175.1, 28.003),
    (-10560.3, -1187.79, 28.084),
];

#[table(accessor = game_sirra_summon)]
pub struct SirraSummon {
    #[primary_key]
    pub sirra: u64,
    pub stitches: Option<u64>,
    pub ready_ms: u64,
}

crate::outside_table_catalog!(game_sirra_summon);

impl SirraSummon {
    fn initial(sirra: u64, now: u64) -> Self {
        Self {
            sirra,
            stitches: None,
            ready_ms: now + 3000,
        }
    }

    fn ready(&self, now: u64) -> bool {
        self.stitches.is_none() && now > self.ready_ms
    }

    fn ended(&mut self, actor: u64, now: u64) -> bool {
        if self.stitches != Some(actor) {
            return false;
        }
        self.stitches = None;
        self.ready_ms = now + 600_000;
        true
    }
}

pub(super) fn reset(ctx: &ReducerContext, sirra: u64) {
    let table = ctx.db.game_sirra_summon();
    let initial = SirraSummon::initial(sirra, time::now_ms(ctx));
    match table.sirra().find(sirra) {
        Some(row) if row.stitches.is_some() => {}
        Some(_) => {
            table.sirra().update(initial);
        }
        None => {
            table.insert(initial);
        }
    }
}

pub(super) fn ended(ctx: &ReducerContext, sirra: u64, actor: u64) {
    let table = ctx.db.game_sirra_summon();
    if let Some(mut row) = table.sirra().find(sirra) {
        // Corpse removal must not restart the cooldown or cancel a later walk.
        if row.ended(actor, time::now_ms(ctx)) {
            table.sirra().update(row);
            ctx.db.game_stitches_escort().actor().delete(actor);
        }
    }
}

#[table(accessor = game_stitches_escort, scheduled(advance_stitches))]
pub struct StitchesEscort {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
    #[unique]
    pub actor: u64,
    pub life: u64,
    pub point: u8,
}

crate::outside_table_catalog!(game_stitches_escort);

fn after(ctx: &ReducerContext, delay_ms: u64) -> ScheduleAt {
    time::schedule_time(
        ctx,
        time::now(ctx) + TimeDuration::from_micros(delay_ms as i64 * 1000),
    )
}

pub(crate) fn summon(ctx: &ReducerContext, sirra: u64) -> bool {
    let table = ctx.db.game_sirra_summon();
    // A Sirra already present at module upgrade has passed her initial delay.
    if table
        .sirra()
        .find(sirra)
        .is_some_and(|row| !row.ready(time::now_ms(ctx)))
    {
        return false;
    }
    let entities = ctx.db.game_world_entity();
    let Some(giver) = entities
        .guid()
        .find(sirra)
        .filter(|unit| !unit.dead && unit.entry == 268)
    else {
        return false;
    };
    let location = SummonLocation {
        x: -10277.63,
        y: 54.27,
        z: 42.2,
        orientation: 4.22,
        lifetime_ms: 0,
        despawn: SummonDespawn::WithCorpse,
    };
    let actor = match place_temporary_summon(ctx, &giver, 412, location) {
        Ok(actor) => actor,
        Err(error) => {
            spacetimedb::log::warn!("Sirra could not summon Stitches: {error}");
            return false;
        }
    };
    let Some(mut unit) = entities.guid().find(actor).filter(|unit| !unit.dead) else {
        return false;
    };
    unit.scale_x = 2.0;
    unit.update(ctx);
    let _ = mobility::set_active_object(ctx, actor, true);
    table.sirra().delete(sirra);
    table.insert(SirraSummon {
        sirra,
        stitches: Some(actor),
        ready_ms: 0,
    });
    ctx.db.game_stitches_escort().insert(StitchesEscort {
        scheduled_id: 0,
        scheduled_at: after(ctx, 2500),
        actor,
        life: super::current_life_seq(ctx, actor),
        point: 0,
    });
    true
}

fn next(point: u8) -> Option<(u8, u64)> {
    (usize::from(point) + 1 < ROUTE.len()).then(|| (point + 1, if point == 0 { 5001 } else { 1 }))
}

#[reducer]
pub fn advance_stitches(ctx: &ReducerContext, row: StitchesEscort) {
    let escorts = ctx.db.game_stitches_escort();
    if !time::scheduler_authorized(ctx) || !escorts.scheduled_id().delete(row.scheduled_id) {
        return;
    }
    let mut row = row;
    let actor = row.actor;
    let Some(unit) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(actor)
        .filter(|unit| {
            !unit.dead && unit.entry == 412 && super::current_life_seq(ctx, actor) == row.life
        })
    else {
        return;
    };
    let now = time::now_micros(ctx);
    let legs = ctx.db.game_creature_spline();
    let leg = legs.guid().find(actor);
    // Combat may interrupt a leg. Retry the same destination after evade.
    let mut delay = 1000;
    if !unit.in_combat()
        && !movement::returning_home(ctx, actor)
        && !crate::world::leg_in_flight(&unit, leg.as_ref(), now)
    {
        let at = crate::world::position_on_leg(&unit, leg.as_ref(), now);
        let to = ROUTE[usize::from(row.point)];
        if (at.x - to.0).hypot(at.y - to.1) <= 0.5 {
            let revision = eventai::current_definition_revision(ctx, actor);
            let Some((point, wait)) = next(row.point) else {
                let home = HomePosition::Provided(HomePose {
                    x: at.x.to_bits(),
                    y: at.y.to_bits(),
                    z: at.z.to_bits(),
                    facing: 1.64_f32.to_bits(),
                });
                movement::apply(ctx, actor, revision, MovementOperation::SetHome(home));
                let wander = IdleMovementIntent::RandomAroundHomePosition(RandomMovementIntent {
                    radius_yd: 5,
                });
                movement::apply(ctx, actor, revision, MovementOperation::ReplaceIdle(wander));
                return;
            };
            movement::apply(
                ctx,
                actor,
                revision,
                MovementOperation::SetHome(HomePosition::Current),
            );
            row.point = point;
            delay = wait;
        } else {
            let walk = ScriptedMove {
                to,
                run: false,
                travel_ms: 0,
                pathfinding: true,
                inform_point: None,
            };
            if let Err(error) = walk.start(ctx, actor) {
                spacetimedb::log::warn!("Stitches waypoint {}: {error}", row.point);
            } else if let Some(leg) = legs.guid().find(actor) {
                delay = (leg.start_micros + u64::from(leg.dur_ms) * 1000)
                    .saturating_sub(now)
                    .div_ceil(1000)
                    .max(1);
            }
        }
    }
    row.scheduled_id = 0;
    row.scheduled_at = after(ctx, delay);
    escorts.insert(row);
}

#[test]
fn only_the_active_stitches_starts_sirras_ten_minute_cooldown() {
    let mut row = SirraSummon::initial(1, 0);
    assert!(!row.ready(3000));
    assert!(row.ready(3001));
    row.stitches = Some(2);
    assert!(!row.ready(900_000));
    assert!(!row.ended(3, 900_000));
    assert!(row.ended(2, 900_000));
    assert!(!row.ended(2, 960_000));
    assert!(!row.ready(1_500_000));
    assert!(row.ready(1_500_001));
}

#[test]
fn walk_waits_at_spawn_and_ends_in_darkshire_without_looping() {
    assert_eq!(ROUTE[0], (-10277.6, 54.27, 42.2));
    assert_eq!(next(0), Some((1, 5001)));
    for point in 1..65 {
        assert_eq!(next(point), Some((point + 1, 1)));
    }
    assert_eq!(ROUTE[65], (-10560.3, -1187.79, 28.084));
    assert_eq!(next(65), None);
}
