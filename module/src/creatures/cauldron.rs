//! Western Plaguelands, npc_the_scourge_cauldron.
use super::{
    ai::{stealth_response, StealthResponse},
    catalogue::game_creature_display,
    eventai::mobility::SummonDespawn,
    tick::game_creature_corpse_timer,
    SummonLocation,
};
use crate::{
    combat, game_creature_spawn, game_world_entity, helpers, modifiers, quest, taxi, terrain, time,
    world, WorldEntity,
};
use lyracore_shared::{spell::taxonomy::A_FLAG, terrain::CELL_SIZE};
use spacetimedb::{ReducerContext, TimeDuration, Timestamp};
use std::collections::HashSet;

const CAULDRON: u32 = 11152;
const LIFETIME_MS: u32 = 600_000;
pub(super) const NOTIFY_RADIUS: f32 = 40.0;

fn lord_for(area: u32, incomplete: impl FnMut(u32) -> bool) -> Option<u32> {
    let (quests, lord) = match area {
        199 => ([5216, 5229], 11075), // Felstone Field
        200 => ([5219, 5231], 11077), // Dalson's Tears
        201 => ([5225, 5235], 11078), // Gahrron's Withering
        202 => ([5222, 5233], 11076), // Writhing Haunt
        _ => return None,
    };
    quests.into_iter().any(incomplete).then_some(lord)
}

// RelocationNotifyEvent visits whole grid cells around the moving player. The script
// adds no attack-distance, vertical or terrain ray check of its own.
fn visits_cell(player: f32, cauldron: f32, radius: f32) -> bool {
    let cell = (cauldron / CELL_SIZE).floor();
    ((player - radius) / CELL_SIZE).floor() <= cell
        && cell <= ((player + radius) / CELL_SIZE).floor()
}

pub(super) fn visible(
    ctx: &ReducerContext,
    cauldron: &WorldEntity,
    at: world::Position,
    player: &WorldEntity,
) -> bool {
    let pos = world::position(ctx, player);
    let radius = NOTIFY_RADIUS + combat::reach::bounding_radius(ctx, player);
    if !visits_cell(pos.x, at.x, radius)
        || !visits_cell(pos.y, at.y, radius)
        || taxi::is_in_flight(ctx, player.guid)
    {
        return false;
    }
    // The level-one trigger has no invisibility detection or stealth bonus.
    const MOD_INVISIBILITY: i32 = 18;
    let mut invisible = false;
    let (_, stealth) =
        modifiers::concealment(modifiers::aura_amounts(ctx, player.guid).inspect(|a| {
            invisible |= a.kind == A_FLAG && a.p1 == MOD_INVISIBILITY;
        }));
    !invisible
        && stealth.is_none_or(|skill| {
            let (sin, cos) = at.orientation.sin_cos();
            let front = (pos.x - at.x) * cos + (pos.y - at.y) * sin >= 0.0;
            stealth_response(
                cauldron.level,
                player.level,
                0,
                skill,
                front,
                at.dist_sq(&pos).sqrt(),
            ) == StealthResponse::Detect
        })
}

fn location(at: world::Position, radii: f32) -> SummonLocation {
    // SummonCreature with zero coordinates uses GetClosePoint at CONTACT_DISTANCE.
    let (sin, cos) = at.orientation.sin_cos();
    SummonLocation {
        x: at.x + (radii + 0.5) * cos,
        y: at.y + (radii + 0.5) * sin,
        z: at.z,
        orientation: at.orientation,
        lifetime_ms: LIFETIME_MS,
        despawn: SummonDespawn::TimedOrDead,
    }
}

fn respawn_at(now: Timestamp, rolled: Timestamp) -> Timestamp {
    let minimum = TimeDuration::from_micros(i64::from(LIFETIME_MS) * 1000);
    rolled.max(now.checked_add(minimum).unwrap_or(rolled))
}

pub(super) fn update(ctx: &ReducerContext, awake: &HashSet<u64>) {
    for unit in ctx.db.game_world_entity().by_entry().filter(CAULDRON) {
        if unit.dead || !awake.contains(&unit.guid) {
            continue;
        }
        let at = world::position(ctx, &unit);
        let Some(area) = terrain::area_id_at_height(ctx, unit.map_id, at.x, at.y, at.z) else {
            continue;
        };
        // Include the far edge of the last visited cell and room for the player model.
        let players = helpers::entities_near(
            ctx,
            unit.map_id,
            unit.instance_id,
            at.x,
            at.y,
            NOTIFY_RADIUS + CELL_SIZE + 5.0,
        );
        let Some(lord) = players
            .iter()
            .filter(|p| p.is_player() && !p.dead)
            .find_map(|p| {
                lord_for(area, |q| quest::quest_is_incomplete(ctx, p.guid, q))
                    .filter(|_| visible(ctx, &unit, at, p))
            })
        else {
            continue;
        };

        // Each lord has one unscaled display.
        let lord_radius = ctx
            .db
            .game_creature_display()
            .by_entry()
            .filter(lord)
            .next()
            .map_or(0.389, |d| d.bounding_radius);
        let mut point = location(at, combat::reach::bounding_radius(ctx, &unit) + lord_radius);
        point.z = terrain::snap_z(ctx, unit.map_id, unit.instance_id, point.x, point.y, at.z);
        if let Err(error) = super::place_temporary_summon(ctx, &unit, lord, point) {
            spacetimedb::log::warn!(
                "Scourge Cauldron {} could not summon {lord}: {error}",
                unit.guid
            );
        }
        // DoDie runs even on summon failure, and leaves the spawn's imported range intact.
        if combat::force_creature_death(ctx, unit.guid) {
            let spawns = ctx.db.game_creature_spawn();
            if let Some(mut spawn) = spawns.guid().find(unit.guid) {
                spawn.respawn_at = respawn_at(time::now(ctx), spawn.respawn_at);
                spawns.guid().update(spawn);
            }
            let timers = ctx.db.game_creature_corpse_timer();
            if let Some(mut timer) = timers.creature_guid().find(unit.guid) {
                timer.base_secs = timer.base_secs.max(LIFETIME_MS / 1000);
                timers.creature_guid().update(timer);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_farm_has_its_own_pair_of_targets_and_lord() {
        for (area, alliance, horde, lord) in [
            (199, 5216, 5229, 11075),
            (200, 5219, 5231, 11077),
            (201, 5225, 5235, 11078),
            (202, 5222, 5233, 11076),
        ] {
            assert_eq!(lord_for(area, |q| q == alliance), Some(lord));
            assert_eq!(lord_for(area, |q| q == horde), Some(lord));
            assert_eq!(lord_for(area, |_| false), None);
            assert_eq!(lord_for(area, |q| q != alliance && q != horde), None);
        }
        assert_eq!(lord_for(203, |_| true), None);
    }

    #[test]
    fn player_notification_includes_the_whole_last_cell() {
        assert!(visits_cell(-42., -1., 40.));
        assert!(!visits_cell(-42., 1., 40.));
        assert!(visits_cell(42., 1., 40.));
        assert!(!visits_cell(42., -1., 40.));
    }

    #[test]
    fn lord_appears_in_front_until_death_or_ten_minutes() {
        let at = world::Position {
            x: 1.,
            y: 2.,
            z: 3.,
            orientation: std::f32::consts::FRAC_PI_2,
        };
        let point = location(at, 1.5);
        assert!((point.x - 1.).abs() < 0.001);
        assert_eq!(
            (point.y, point.z, point.orientation),
            (4., 3., at.orientation)
        );
        assert_eq!(point.lifetime_ms, 600_000);
        assert_eq!(point.despawn, SummonDespawn::TimedOrDead);
    }

    #[test]
    fn death_extends_the_imported_delay_and_preserves_longer_rolls() {
        let at = |seconds: i64| Timestamp::from_micros_since_unix_epoch(seconds * 1_000_000_i64);
        assert_eq!(respawn_at(at(10), at(483)), at(610));
        assert_eq!(respawn_at(at(10), at(710)), at(710));
    }
}
