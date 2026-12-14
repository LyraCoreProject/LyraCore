//! Quest callbacks that run outside database scripts.
use crate::creatures::{
    eventai::mobility::{game_creature_ai_summon_origin, place_object_summon, SummonDespawn},
    SummonLocation, TickScope,
};
use crate::{game_gameobject, game_world_entity};
use spacetimedb::ReducerContext;

const HELCULAR: u32 = 2433;

fn grave_summon(grave: u64, mut origins: impl Iterator<Item = u64>) -> Option<SummonLocation> {
    (!origins.any(|owner| owner == grave)).then_some(SummonLocation {
        x: -741.982,
        y: -621.186,
        z: 18.3853,
        orientation: 2.05043,
        lifetime_ms: 0,
        despawn: SummonDespawn::WithCorpse,
    })
}

pub(super) fn grave(ctx: &ReducerContext, guid: u64) {
    let Some(go) = ctx.db.game_gameobject().guid().find(guid) else {
        return;
    };
    // The corpse still belongs to the grave until the summon leaves the map.
    let origins = ctx
        .db
        .game_world_entity()
        .by_entry()
        .filter(HELCULAR)
        .filter_map(|unit| {
            ctx.db
                .game_creature_ai_summon_origin()
                .creature_guid()
                .find(unit.guid)
                .map(|row| row.summoner_guid)
        });
    if let Some(at) = grave_summon(guid, origins) {
        if let Err(error) = place_object_summon(ctx, &go, HELCULAR, at) {
            spacetimedb::log::warn!("Helcular's Grave: {error}");
        }
    }
}

fn sky_lord_in_range(
    at: crate::world::Position,
    player: crate::world::Position,
    radii: f32,
) -> bool {
    at.dist_2d_sq(&player) < (10.0 + radii).powi(2)
}

pub(crate) fn fallen_sky_lords(ctx: &ReducerContext, scope: &TickScope) {
    use crate::{combat::reach::bounding_radius, helpers, world};

    for entry in 14026u32..=14031 {
        let quest = if entry <= 14028 { 7302 } else { 7301 };
        for trigger in ctx.db.game_world_entity().by_entry().filter(entry) {
            if trigger.dead || !scope.owns(trigger.guid, trigger.instance_id) {
                continue;
            }
            let at = world::position(ctx, &trigger);
            let radius = bounding_radius(ctx, &trigger);
            let players = helpers::entities_near(
                ctx,
                trigger.map_id,
                trigger.instance_id,
                at.x,
                at.y,
                15.0 + radius,
            );
            for player in players {
                if player.is_player()
                    && !player.dead
                    && sky_lord_in_range(
                        at,
                        world::position(ctx, &player),
                        radius + bounding_radius(ctx, &player),
                    )
                    && super::quest_is_incomplete(ctx, player.guid, quest)
                {
                    super::credit_kill(ctx, player.guid, entry, trigger.guid);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fallen_sky_lords_uses_horizontal_distance_and_both_model_radii() {
        use crate::world::Position;
        let at = Position {
            x: 0.,
            y: 0.,
            z: 0.,
            orientation: 0.,
        };
        let player = Position {
            x: 10.5,
            z: 35.,
            ..at
        };
        assert!(sky_lord_in_range(at, player, 0.75));
        assert!(!sky_lord_in_range(at, player, 0.5));
    }

    #[test]
    fn helcular_blocks_only_his_own_grave_until_corpse_removal() {
        assert!(grave_summon(17, [42, 17].into_iter()).is_none());
        let at = grave_summon(17, [42].into_iter()).unwrap();
        assert_eq!(at.despawn, SummonDespawn::WithCorpse);
        assert_eq!((at.x, at.y, at.z), (-741.982, -621.186, 18.3853));
    }
}
