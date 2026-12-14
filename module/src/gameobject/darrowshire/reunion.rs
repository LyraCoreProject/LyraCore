//! npc_joseph_redpathAI continues after the Relic Bundle and its troops vanish.
use super::{living, mobility, say_by_guid, world, ScriptedMove, WorldEntity, JOSEPH};
use crate::game_world_entity;
use lyracore_shared::constants::npc_flags::GOSSIP;
use spacetimedb::{reducer, table, ReducerContext, ScheduleAt, Table, TimeDuration};

const PAMELA: u32 = 10926;

#[table(accessor = game_redpath_reunion, scheduled(advance_redpath_reunion))]
pub struct RedpathReunion {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
    #[unique]
    pub actor: u64,
    pub life: u64,
    pub step: u8,
}
crate::outside_table_catalog!(game_redpath_reunion);

fn schedule(ctx: &ReducerContext, actor: u64, step: u8, delay_ms: i64) {
    let at = crate::time::now(ctx) + TimeDuration::from_micros(delay_ms * 1000);
    let timers = ctx.db.game_redpath_reunion();
    timers.actor().delete(actor);
    timers.insert(RedpathReunion {
        scheduled_id: 0,
        scheduled_at: crate::time::schedule_time(ctx, at),
        actor,
        life: mobility::summon_life_seq(ctx, actor),
        step,
    });
}

pub(crate) fn greet(ctx: &ReducerContext, player: u64, joseph: WorldEntity) {
    if !crate::quest::quest_is_incomplete(ctx, player, 5721) {
        return;
    }
    let actor = joseph.guid;
    crate::quest::credit_kill(ctx, player, JOSEPH, actor);
    let _ = crate::creatures::rest::play_emote(ctx, joseph, 20, 0);
    // Every visitor can earn credit during this first wait. Only the first starts it.
    if ctx
        .db
        .game_redpath_reunion()
        .actor()
        .find(actor)
        .is_none_or(|timer| timer.life != mobility::summon_life_seq(ctx, actor))
    {
        schedule(ctx, actor, 0, 30_000);
    }
}

fn pamela(ctx: &ReducerContext, joseph: &WorldEntity, radius: f32) -> Option<WorldEntity> {
    ctx.db
        .game_world_entity()
        .by_entry()
        .filter(PAMELA)
        .filter(|u| {
            !u.dead && crate::helpers::in_same_partition(u, joseph.map_id, joseph.instance_id)
        })
        .map(|u| (world::distance_sq(ctx, joseph, &u), u))
        .filter(|(distance, _)| *distance < radius * radius)
        .min_by(|(left, _), (right, _)| left.total_cmp(right))
        .map(|(_, u)| u)
}

fn walk(ctx: &ReducerContext, actor: &WorldEntity, point: u32, to: (f32, f32, f32), speed: f32) {
    let at = world::position(ctx, actor);
    let distance = (at.x - to.0).hypot(at.y - to.1).hypot(at.z - to.2);
    let _ = ScriptedMove {
        to,
        run: speed == 4.0,
        travel_ms: (distance * 1000.0 / speed) as u32,
        pathfinding: true,
        inform_point: Some(point),
    }
    .start(ctx, actor.guid);
}

fn contact(from: world::Position, to: world::Position, reach: f32) -> (f32, f32, f32) {
    let distance = (from.x - to.x).hypot(from.y - to.y);
    if distance <= reach {
        return from.point();
    }
    (
        to.x + (from.x - to.x) * reach / distance,
        to.y + (from.y - to.y) * reach / distance,
        to.z,
    )
}

pub(super) fn arrived(ctx: &ReducerContext, joseph: &WorldEntity, point: u32) {
    use crate::combat::reach::bounding_radius;
    use crate::creatures::eventai::movement::apply_relay_facing;
    match point {
        0 => walk(ctx, joseph, 1, (1434.22, -3668.756, 76.671), 1.5),
        1 => {
            walk(ctx, joseph, 2, (1438.526, -3632.733, 78.268), 1.2);
            say_by_guid(ctx, joseph.guid, 7397);
            schedule(ctx, joseph.guid, 1, 3000);
        }
        2 => {
            let Some(child) = pamela(ctx, joseph, 150.0) else {
                schedule(ctx, joseph.guid, 2, 1);
                return;
            };
            say_by_guid(ctx, child.guid, 7400);
            let to = contact(
                world::position(ctx, joseph),
                world::position(ctx, &child),
                1.0 + bounding_radius(ctx, joseph) + bounding_radius(ctx, &child),
            );
            walk(ctx, joseph, 3, to, 4.0);
        }
        3 => {
            if let Some(child) = pamela(ctx, joseph, 20.0) {
                let _ = apply_relay_facing(ctx, joseph.guid, Some(child.guid));
                let _ = apply_relay_facing(ctx, child.guid, Some(joseph.guid));
            }
            schedule(ctx, joseph.guid, 2, 2000);
        }
        _ => {}
    }
}

#[reducer]
pub fn advance_redpath_reunion(ctx: &ReducerContext, timer: RedpathReunion) {
    let actor = timer.actor;
    if !crate::time::scheduler_authorized(ctx)
        || !ctx
            .db
            .game_redpath_reunion()
            .scheduled_id()
            .delete(timer.scheduled_id)
        || mobility::summon_life_seq(ctx, actor) != timer.life
    {
        return;
    }
    let Some(mut joseph) = living(ctx, actor).filter(|u| u.entry == JOSEPH) else {
        return;
    };
    match timer.step {
        0 => {
            joseph.npc_flags &= !GOSSIP;
            walk(
                ctx,
                &joseph.update(ctx),
                0,
                (1431.501, -3684.229, 75.726),
                1.5,
            );
        }
        1 => {
            if let Some(child) = pamela(ctx, &joseph, 150.0) {
                say_by_guid(ctx, child.guid, 7399);
                walk(ctx, &child, 0, (1450.733, -3599.974, 85.621), 4.0);
            }
        }
        2 | 4 => {
            if let Some(child) = pamela(ctx, &joseph, 150.0) {
                say_by_guid(ctx, child.guid, if timer.step == 2 { 7401 } else { 7402 });
            }
            schedule(
                ctx,
                actor,
                timer.step + 1,
                if timer.step == 2 { 5000 } else { 4000 },
            );
        }
        3 => {
            say_by_guid(ctx, actor, 7398);
            schedule(ctx, actor, 4, 3000);
        }
        5 => {
            say_by_guid(ctx, actor, 7403);
            if let Some(child) = pamela(ctx, &joseph, 150.0) {
                let _ = mobility::force_despawn(ctx, child.guid, 4000);
            }
            joseph.npc_flags |= GOSSIP;
            joseph.update(ctx);
            let _ = mobility::force_despawn(ctx, actor, 6000);
        }
        _ => {}
    }
}

#[test]
fn joseph_stops_a_yard_beyond_both_models_without_backtracking() {
    let p = world::Position {
        x: 3.,
        y: 2.,
        z: 1.,
        orientation: 0.,
    };
    let j = world::Position { x: 9., ..p };
    assert_eq!(contact(j, p, 2.), (5., 2., 1.));
    assert_eq!(contact(p, p, 2.), p.point());
}
