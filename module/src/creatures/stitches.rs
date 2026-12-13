//! duskwood.cpp — Sirra Von'Indi and the watchmen on Stitches' road to Darkshire.
pub(crate) mod blomberg;
pub(super) mod selkin;

use super::{
    eventai::{
        self,
        mobility::{self, game_creature_ai_summon_expiry, SummonDespawn},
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
            dismiss_watchmen(ctx, actor);
        }
    }
}

// The escort ends at point 65, but its surviving watchmen stay until Stitches dies.
// Summon life numbers remain distinct even when a temporary GUID is reused.
#[table(accessor = game_stitches_watchman, index(accessor = by_stitches, btree(columns = [stitches])))]
pub struct StitchesWatchman {
    #[primary_key]
    pub life: u64,
    pub guid: u64,
    pub stitches: u64,
}

crate::outside_table_catalog!(game_stitches_watchman);

// SummonWatchman sets both delays on the summon, never on the template.
pub(super) const WATCHMAN_DELAYS_SECS: (u32, u32) = (3600, 7 * 24 * 3600);

fn watchman_entry(entry: u32) -> bool {
    matches!(entry, 1000 | 1001 | 1098..=1101 | 1203 | 1204)
}

pub(super) fn is_watchman(ctx: &ReducerContext, guid: u64, entry: u32) -> bool {
    if !watchman_entry(entry) {
        return false;
    }
    let life = mobility::summon_life_seq(ctx, guid);
    life != 0
        && ctx
            .db
            .game_stitches_watchman()
            .life()
            .find(life)
            .is_some_and(|row| row.guid == guid)
}

pub(super) fn refresh_watchman_decay(ctx: &ReducerContext, guid: u64) {
    // Stitches may already be gone. The summon check cached the old one-hour
    // limit at death; let it read the extended loot deadline on its next wake.
    let expiries = ctx.db.game_creature_ai_summon_expiry();
    if let Some(mut expiry) = expiries
        .creature_guid()
        .find(guid)
        .filter(|row| row.despawn == SummonDespawn::Corpse)
    {
        expiry.despawn = SummonDespawn::WithCorpse;
        expiries.scheduled_id().update(expiry);
    }
}

fn dismiss_watchmen(ctx: &ReducerContext, actor: u64) {
    let rows = ctx.db.game_stitches_watchman();
    for row in rows.by_stitches().filter(actor) {
        rows.life().delete(row.life);
        // SummonedCreatureJustDied leaves a fallen watchman's corpse to decay.
        if mobility::summon_life_seq(ctx, row.guid) == row.life
            && ctx
                .db
                .game_world_entity()
                .guid()
                .find(row.guid)
                .is_some_and(|unit| !unit.dead)
        {
            ctx.db.game_stitches_escort().actor().delete(row.guid);
            super::despawn_creature_entity(ctx, row.guid);
        }
    }
}

type Watchman = (u32, f32, f32, f32, f32);

fn watchmen(point: u8) -> &'static [Watchman] {
    match point {
        31 => &[
            (1001, -10912.09, -394.11, 41.11, 5.93),
            (1000, -10909.53, -397.48, 41.14, 5.93),
        ],
        // Point 34 searches for an existing Cutford, never summons one.
        39 => &[
            (1100, -10618.22, -1185.36, 28.58, 5.93),
            (1099, -10618.9, -1182.15, 28.57, 5.93),
            (1098, -10616.64, -1181.67, 28.49, 5.93),
            (1101, -10615.99, -1184.56, 28.46, 5.93),
        ],
        61 => &[
            (1203, -10574.31, -1179.06, 28.03, 3.05),
            (1204, -10575.13, -1170.07, 28.25, 3.61),
        ],
        _ => &[],
    }
}

fn guard_post(entry: u32) -> Option<(f32, f32, f32)> {
    match entry {
        1001 => Some((-10905.52, -374.1, 39.88)),
        1000 => Some((-10_902.212, -375.488_5, 40.000_954)),
        _ => None,
    }
}

fn summon_watchmen(ctx: &ReducerContext, actor: &crate::WorldEntity, point: u8) {
    for &(entry, x, y, z, orientation) in watchmen(point) {
        let location = SummonLocation {
            x,
            y,
            z,
            orientation,
            lifetime_ms: WATCHMAN_DELAYS_SECS.1 * 1000,
            despawn: SummonDespawn::WithCorpse,
        };
        let guid = match place_temporary_summon(ctx, actor, entry, location) {
            Ok(guid) => guid,
            Err(error) => {
                spacetimedb::log::warn!("Stitches could not summon {entry}: {error}");
                continue;
            }
        };
        let life = mobility::summon_life_seq(ctx, guid);
        if life == 0 {
            continue; // A spawn callback already removed this summon.
        }
        ctx.db.game_stitches_watchman().insert(StitchesWatchman {
            life,
            guid,
            stitches: actor.guid,
        });
        let _ = mobility::set_active_object(ctx, guid, true);
        if entry == blomberg::ENTRY {
            blomberg::summoned(ctx, guid, life);
        }
        if entry == selkin::ENTRY {
            start_escort(ctx, guid, life);
        } else if let Some((x, y, z)) = guard_post(entry) {
            let home = HomePosition::Provided(HomePose {
                x: x.to_bits(),
                y: y.to_bits(),
                z: z.to_bits(),
                facing: 0,
            });
            movement::apply(
                ctx,
                guid,
                eventai::current_definition_revision(ctx, guid),
                MovementOperation::SetHome(home),
            );
            let run = ScriptedMove {
                to: (x, y, z),
                run: true,
                travel_ms: 0,
                pathfinding: true,
                inform_point: None,
            };
            if let Err(error) = run.start(ctx, guid) {
                spacetimedb::log::warn!("Watcher {entry} could not reach his post: {error}");
            }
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
    #[default(0u64)]
    pub wait_until_ms: u64,
    #[default(None::<u64>)]
    pub paused_at_ms: Option<u64>,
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
    start_escort(ctx, actor, super::current_life_seq(ctx, actor));
    true
}

fn start_escort(ctx: &ReducerContext, actor: u64, life: u64) {
    // A previous life may still have a wake scheduled during the five-minute wait.
    let escorts = ctx.db.game_stitches_escort();
    escorts.actor().delete(actor);
    escorts.insert(StitchesEscort {
        scheduled_id: 0,
        scheduled_at: after(ctx, 2500),
        actor,
        life,
        point: 0,
        wait_until_ms: time::now_ms(ctx) + 2500,
        paused_at_ms: None,
    });
}

// ScriptedEscortAI stops its waypoint clock through combat and the return trip.
// Keep the scheduled wake and check the extended deadline when it fires.
impl StitchesEscort {
    fn pause_wait(&mut self, now: u64, paused: bool) {
        if paused {
            if self.wait_until_ms > now {
                self.paused_at_ms.get_or_insert(now);
            }
        } else if let Some(start) = self.paused_at_ms.take() {
            self.wait_until_ms += now.saturating_sub(start);
        }
    }
}

pub(super) fn combat(ctx: &ReducerContext, actor: u64, engaged: bool) {
    let escorts = ctx.db.game_stitches_escort();
    if let Some(mut row) = escorts.actor().find(actor) {
        row.pause_wait(time::now_ms(ctx), engaged);
        escorts.scheduled_id().update(row);
    }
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
            !unit.dead
                && matches!(unit.entry, 412 | selkin::ENTRY)
                && super::current_life_seq(ctx, actor) == row.life
        })
    else {
        return;
    };
    let now = time::now_micros(ctx);
    let legs = ctx.db.game_creature_spline();
    let leg = legs.guid().find(actor);
    // Combat may interrupt a leg. Retry the same destination after evade.
    let mut delay = 1000;
    let paused = unit.in_combat() || movement::returning_home(ctx, actor);
    let now_ms = time::now_ms(ctx);
    row.pause_wait(now_ms, paused);
    if !paused && row.wait_until_ms > now_ms {
        delay = row.wait_until_ms - now_ms;
    } else if !paused && !crate::world::leg_in_flight(&unit, leg.as_ref(), now) {
        let at = crate::world::position_on_leg(&unit, leg.as_ref(), now);
        let is_selkin = unit.entry == selkin::ENTRY;
        let point = usize::from(row.point);
        let to = if is_selkin {
            selkin::ROUTE[point]
        } else {
            ROUTE[point]
        };
        if (at.x - to.0).hypot(at.y - to.1) <= 0.5 {
            let revision = eventai::current_definition_revision(ctx, actor);
            let following = if is_selkin {
                selkin::next(row.point)
            } else {
                next(row.point)
            };
            let Some((point, wait)) = following else {
                if is_selkin {
                    super::despawn_creature_entity(ctx, actor);
                    return;
                }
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
            if !is_selkin {
                summon_watchmen(ctx, &unit, row.point);
            }
            row.point = point;
            row.wait_until_ms = now_ms + wait;
            delay = wait;
        } else {
            let leg = ScriptedMove {
                to,
                run: is_selkin,
                travel_ms: 0,
                pathfinding: true,
                inform_point: None,
            };
            if let Err(error) = leg.start(ctx, actor) {
                spacetimedb::log::warn!("Escort {} waypoint {}: {error}", unit.entry, row.point);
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

#[test]
fn stitches_calls_eight_watchmen_in_three_waves() {
    let waves: Vec<_> = (0..ROUTE.len() as u8)
        .flat_map(|point| watchmen(point).iter().map(move |w| (point, w.0)))
        .collect();
    assert_eq!(
        waves,
        [
            (31, 1001),
            (31, 1000),
            (39, 1100),
            (39, 1099),
            (39, 1098),
            (39, 1101),
            (61, 1203),
            (61, 1204)
        ]
    );
    assert!(!watchman_entry(1436)); // Cutford is already on the road.
    for (point, entry) in waves {
        assert!(watchman_entry(entry));
        assert_eq!(guard_post(entry).is_some(), point == 31);
    }
    assert_eq!(watchmen(61)[1], (1204, -10575.13, -1170.07, 28.25, 3.61));
}

#[test]
fn selkin_wait_excludes_combat_and_return_time() {
    let mut row = StitchesEscort {
        scheduled_id: 0,
        scheduled_at: TimeDuration::from_micros(1).into(),
        actor: 1,
        life: 2,
        point: 14,
        wait_until_ms: 300_001,
        paused_at_ms: None,
    };
    row.pause_wait(120_000, true);
    row.pause_wait(300_001, true);
    row.pause_wait(400_000, false);
    row.pause_wait(410_000, false);
    assert_eq!(row.wait_until_ms, 580_001);
    row.pause_wait(590_000, true);
    assert_eq!(row.paused_at_ms, None);
}
