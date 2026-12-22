//! vmangos Map::ScriptCommand_Emote and Creature's TargetedEmoteEvent and cleanup.
use lyracore_shared::constants::unit_flags;
use spacetimedb::{reducer, table, ReducerContext, ScheduleAt, Table, Timestamp};

use super::movement::{self, AuthoredIdleMovement};
use crate::creatures::{cycle, leg, rest, tick::game_creature_spline};
use crate::{game_creature_waypoint, game_world_entity, WorldEntity};

const TURN_MS: u64 = 2_000;
const CLEANUP_MS: u64 = 6_000;
const PAUSE_MS: u32 = 8_000;

#[table(
    accessor = game_creature_targeted_emote,
    name = "volatile_game_creature_targeted_emote",
    scheduled(advance_targeted_emote)
)]
pub struct TargetedEmote {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
    #[unique]
    pub creature_guid: u64,
    pub target_guid: u64,
    pub emote_id: u32,
    pub orientation: f32,
    pub cleanup_ms: u64,
    pub cleanup: bool,
}

fn due(ctx: &ReducerContext, ms: u64) -> ScheduleAt {
    let micros = i64::try_from(ms.saturating_mul(1_000)).unwrap_or(i64::MAX);
    crate::time::schedule_time(ctx, Timestamp::from_micros_since_unix_epoch(micros))
}

fn in_combat(ctx: &ReducerContext, source: &WorldEntity) -> bool {
    source.unit_flags & unit_flags::IN_COMBAT != 0 || crate::combat::is_engaged(ctx, source.guid)
}

fn target(ctx: &ReducerContext, source: &WorldEntity, guid: u64) -> Option<WorldEntity> {
    ctx.db
        .game_world_entity()
        .guid()
        .find(guid)
        .filter(|unit| unit.map_id == source.map_id && unit.instance_id == source.instance_id)
}

fn pauses_movement(ctx: &ReducerContext, source: &WorldEntity) -> bool {
    if movement::returning_home(ctx, source.guid) || movement::follow_target(ctx, source).is_some()
    {
        return false;
    }
    if let Some(intent) = movement::intent_of(ctx, source).filter(|intent| intent.idle_active) {
        return matches!(
            intent.idle,
            AuthoredIdleMovement::Patrol
                | AuthoredIdleMovement::RandomAroundHomePosition
                | AuthoredIdleMovement::RandomAroundCurrentPosition
        );
    }
    ctx.db
        .game_creature_waypoint()
        .by_creature()
        .filter(&source.guid)
        .next()
        .is_some()
        || cycle::home_of(ctx, source.guid).is_some_and(|home| home.wanders)
}

pub(super) fn start(
    ctx: &ReducerContext,
    creature_guid: u64,
    emote_id: u32,
    target_guid: u64,
) -> bool {
    let Some(mut source) = ctx.db.game_world_entity().guid().find(creature_guid) else {
        return false;
    };
    let pending = ctx.db.game_creature_targeted_emote();
    if source.is_player()
        || source.dead
        || in_combat(ctx, &source)
        || pending.creature_guid().find(creature_guid).is_some()
        || target(ctx, &source, target_guid).is_none()
    {
        return false;
    }
    if pauses_movement(ctx, &source) {
        leg::stop(ctx, &mut source);
        source.leg_ends_ms = crate::time::now_ms_u32(ctx).wrapping_add(PAUSE_MS);
        source = source.update(ctx);
    }
    let now = crate::time::now_ms(ctx);
    pending.insert(TargetedEmote {
        scheduled_id: 0,
        scheduled_at: due(ctx, now + TURN_MS),
        creature_guid,
        target_guid,
        emote_id,
        orientation: crate::world::position(ctx, &source).orientation,
        cleanup_ms: now + CLEANUP_MS,
        cleanup: false,
    });
    true
}

pub(super) fn cancel(ctx: &ReducerContext, creature_guid: u64) {
    ctx.db
        .game_creature_targeted_emote()
        .creature_guid()
        .delete(creature_guid);
}

#[derive(Debug, PartialEq)]
enum Response {
    Cancel,
    Play(f32),
    Clear(Option<f32>),
}

fn response(
    cleanup: bool,
    idle: bool,
    original: f32,
    direction: impl FnOnce() -> Option<f32>,
) -> Response {
    if cleanup {
        Response::Clear(idle.then_some(original))
    } else if idle {
        direction().map_or(Response::Cancel, Response::Play)
    } else {
        Response::Cancel
    }
}

#[reducer]
pub fn advance_targeted_emote(ctx: &ReducerContext, row: TargetedEmote) {
    if !crate::time::scheduler_authorized(ctx) {
        return;
    }
    let pending = ctx.db.game_creature_targeted_emote();
    if !pending.scheduled_id().delete(row.scheduled_id) {
        return;
    }
    let Some(mut source) = ctx.db.game_world_entity().guid().find(row.creature_guid) else {
        return;
    };
    if source.dead {
        return;
    }
    let spline = ctx.db.game_creature_spline().guid().find(source.guid);
    let idle = !in_combat(ctx, &source)
        && !crate::world::leg_in_flight(&source, spline.as_ref(), crate::time::now_micros(ctx));
    let action = response(row.cleanup, idle, row.orientation, || {
        let unit = target(ctx, &source, row.target_guid)?;
        let at = crate::world::position(ctx, &unit);
        let pose = crate::world::position(ctx, &source);
        Some((at.y - pose.y).atan2(at.x - pose.x))
    });
    match action {
        Response::Cancel => {}
        Response::Clear(orientation) => {
            if let Some(angle) = orientation {
                leg::face(ctx, &mut source, angle);
            }
            source.emote_state = 0;
            source.update(ctx);
        }
        Response::Play(angle) => {
            leg::face(ctx, &mut source, angle);
            let source = source.update(ctx);
            if rest::play_emote(ctx, source, row.emote_id, row.target_guid).is_ok() {
                pending.insert(TargetedEmote {
                    scheduled_id: 0,
                    scheduled_at: due(ctx, row.cleanup_ms),
                    cleanup: true,
                    ..row
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_turn_needs_an_idle_source_and_the_target_still_on_the_map() {
        assert_eq!(
            response(false, true, 1.0, || Some(2.0)),
            Response::Play(2.0)
        );
        assert_eq!(response(false, true, 1.0, || None), Response::Cancel);
        assert_eq!(
            response(false, false, 1.0, || unreachable!()),
            Response::Cancel
        );
    }

    #[test]
    fn cleanup_always_clears_the_state_but_leaves_a_busy_creature_facing_as_it_is() {
        assert_eq!(
            response(true, true, 1.0, || unreachable!()),
            Response::Clear(Some(1.0))
        );
        assert_eq!(
            response(true, false, 1.0, || unreachable!()),
            Response::Clear(None)
        );
    }
}
