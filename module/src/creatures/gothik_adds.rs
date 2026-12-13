//! boss_gothik.cpp::SummonAdd, Reset and OpenTheGate. The seven adds keep
//! their catalogue spell lists and the Deathknight and Rider EventAI scripts.
use super::eventai::mobility::game_creature_ai_summon_origin;
use crate::{
    combat::reach::bounding_radius, encounter::dungeons::naxxramas::gothik, game_world_entity,
    world, WorldEntity,
};
use spacetimedb::ReducerContext;

pub(super) const CORPSE_SECS: u32 = 10;

fn add_entry(entry: u32) -> bool {
    matches!(entry, 16124..=16127 | 16148..=16150)
}

// SetCorpseDelay belongs to Gothik's summons, including survivors after his death.
// Do not depend on the encounter timer, which ends when Gothik dies.
pub(super) fn is_add(ctx: &ReducerContext, unit: &WorldEntity) -> bool {
    if !add_entry(unit.entry) || unit.map_id != 533 || unit.instance_id == 0 {
        return false;
    }
    ctx.db
        .game_creature_ai_summon_origin()
        .creature_guid()
        .find(unit.guid)
        .and_then(|origin| ctx.db.game_world_entity().guid().find(origin.summoner_guid))
        .is_some_and(|boss| {
            boss.entry == gothik::ENTRY
                && boss.map_id == unit.map_id
                && boss.instance_id == unit.instance_id
        })
}

// AllCreaturesMatchingOneEntryInRange uses horizontal distance between bounds.
fn in_range(from: world::Position, to: world::Position, range: f32, radii: f32) -> bool {
    from.dist_2d_sq(&to) < (range + radii).powi(2)
}

pub(crate) fn nearby(ctx: &ReducerContext, boss: &WorldEntity, range: f32) -> Vec<u64> {
    let from = world::position(ctx, boss);
    let radius = bounding_radius(ctx, boss);
    ctx.db
        .game_world_entity()
        .by_cell()
        .filter((boss.map_id, boss.instance_id))
        .filter(|unit| {
            add_entry(unit.entry)
                && in_range(
                    from,
                    world::position(ctx, unit),
                    range,
                    radius + bounding_radius(ctx, unit),
                )
        })
        .map(|unit| unit.guid)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_sides_share_the_short_corpse_delay_but_the_soul_proxy_does_not() {
        assert_eq!(CORPSE_SECS, 10);
        assert_eq!(
            (16123..=16151)
                .filter(|&entry| add_entry(entry))
                .collect::<Vec<_>>(),
            [16124, 16125, 16126, 16127, 16148, 16149, 16150]
        );
    }

    #[test]
    fn reset_reaches_beyond_the_gate_call_and_ignores_balcony_height() {
        let boss = world::Position {
            x: 0.0,
            y: 0.0,
            z: 20.0,
            orientation: 0.0,
        };
        let mut add = world::Position {
            x: 300.5,
            z: 0.0,
            ..boss
        };
        assert!(in_range(boss, add, 300.0, 1.0));
        add.x = 301.0;
        assert!(!in_range(boss, add, 300.0, 1.0));
        assert!(in_range(boss, add, 1000.0, 1.0));
        add.y = 1000.0;
        assert!(!in_range(boss, add, 1000.0, 1.0));
    }
}
