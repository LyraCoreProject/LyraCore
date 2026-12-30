//! Arathi Highlands escorts. Routes follow script_waypoint in pointid order.
use super::{
    eventai::{mobility::SummonDespawn, RelayFlagOperation},
    ignatz::{say_to, Route},
    presentation::apply_relay_unit_flags,
    SummonLocation,
};
use crate::{encounter::dungeons::dialogue, game_world_entity, WorldEntity};
use lyracore_shared::constants::unit_flags::IMMUNE_TO_NPC;
use spacetimedb::ReducerContext;

pub(super) const KINELORY: u32 = 2713;
pub(super) const PROFESSOR: u32 = 2768;

const PLAGUE: Route = &[
    ((-1416.91, -3044.12, 36.21), 0),
    ((-1408.43, -3051.35, 37.79), 0),
    ((-1399.45, -3069.2, 31.25), 0),
    ((-1400.28, -3083.14, 27.06), 0),
    ((-1405.3, -3096.72, 26.36), 0),
    ((-1406.12, -3105.95, 24.82), 0),
    ((-1417.41, -3106.8, 16.61), 0),
    ((-1433.06, -3101.55, 12.56), 0),
    ((-1439.86, -3086.36, 12.29), 0),
    ((-1450.48, -3065.16, 12.58), 5000),
    ((-1456.15, -3055.53, 12.54), 0),
    ((-1459.41, -3035.16, 12.11), 0),
    ((-1472.47, -3034.18, 12.44), 0),
    ((-1495.57, -3034.48, 12.55), 0),
    ((-1524.91, -3035.47, 13.15), 0),
    ((-1549.05, -3037.77, 12.98), 0),
    ((-1555.69, -3028.02, 13.64), 3000),
    ((-1555.69, -3028.02, 13.64), 5000),
    ((-1555.69, -3028.02, 13.64), 2000),
    ((-1551.19, -3037.78, 12.96), 0),
    ((-1584.6, -3048.77, 13.67), 0),
    ((-1602.14, -3042.82, 15.12), 0),
    ((-1610.68, -3027.42, 17.22), 0),
    ((-1601.65, -3007.97, 24.65), 0),
    ((-1581.05, -2992.32, 30.85), 0),
    ((-1559.95, -2979.51, 34.3), 0),
    ((-1536.51, -2969.78, 32.64), 0),
    ((-1511.81, -2961.09, 29.12), 0),
    ((-1484.83, -2960.87, 32.54), 0),
    ((-1458.23, -2966.8, 40.52), 0),
    ((-1440.2, -2971.2, 43.15), 0),
    ((-1427.85, -2989.15, 38.09), 0),
    ((-1420.27, -3008.91, 35.01), 0),
    ((-1427.58, -3032.53, 32.31), 5000),
    ((-1427.4, -3035.17, 32.26), 0),
];

const TREASURE: Route = &[
    ((-2077.73, -2091.17, 9.49), 0),
    ((-2077.99, -2105.33, 13.24), 0),
    ((-2074.6, -2109.67, 14.24), 0),
    ((-2076.6, -2117.46, 16.67), 0),
    ((-2073.51, -2123.46, 18.42), 2000),
    ((-2073.51, -2123.46, 18.42), 4000),
    ((-2066.6, -2131.85, 21.56), 0),
    ((-2053.85, -2143.19, 20.31), 0),
    ((-2043.49, -2153.73, 20.2), 10000),
    ((-2043.49, -2153.73, 20.2), 20000),
    ((-2043.49, -2153.73, 20.2), 10000),
    ((-2043.49, -2153.73, 20.2), 2000),
    ((-2053.85, -2143.19, 20.31), 0),
    ((-2066.6, -2131.85, 21.56), 0),
    ((-2073.51, -2123.46, 18.42), 0),
    ((-2076.6, -2117.46, 16.67), 0),
    ((-2074.6, -2109.67, 14.24), 0),
    ((-2077.99, -2105.33, 13.24), 0),
    ((-2077.73, -2091.17, 9.49), 0),
    ((-2066.41, -2086.21, 8.97), 6000),
    ((-2066.41, -2086.21, 8.97), 2000),
];

pub(super) fn route(entry: u32, quest: u32) -> Option<(Route, u32)> {
    match (entry, quest) {
        (KINELORY, 660) => Some((PLAGUE, 0)),
        (PROFESSOR, 665) => Some((TREASURE, 113)),
        _ => None,
    }
}

pub(super) fn start(ctx: &ReducerContext, unit: &WorldEntity, player: u64) {
    if unit.entry == KINELORY {
        dialogue::say_by_guid(ctx, unit.guid, 816);
        let _ = apply_relay_unit_flags(ctx, unit.guid, IMMUNE_TO_NPC, RelayFlagOperation::Remove);
    } else {
        say_to(ctx, unit.guid, 845, player);
    }
}

pub(super) fn spawn(ctx: &ReducerContext, actor: u64) {
    let _ = apply_relay_unit_flags(ctx, actor, IMMUNE_TO_NPC, RelayFlagOperation::Add);
}

pub(super) fn aggro(ctx: &ReducerContext, unit: &WorldEntity, target: u64) {
    if unit.entry == PROFESSOR {
        dialogue::say_by_guid(ctx, unit.guid, 859);
    } else if ctx
        .db
        .game_world_entity()
        .guid()
        .find(target)
        .is_some_and(|u| u.entry == 2733)
    {
        say_to(ctx, target, 896, unit.guid);
    } else if ctx.random::<u32>().is_multiple_of(10) {
        dialogue::say_by_guid(ctx, unit.guid, 897);
    }
}

pub(super) fn running(entry: u32, next: u8) -> bool {
    matches!((entry, next), (PROFESSOR, 12..) | (KINELORY, 19..))
}

fn credit(entry: u32, point: u8) -> Option<u32> {
    match (entry, point) {
        (KINELORY, 34) => Some(660),
        (PROFESSOR, 20) => Some(665),
        _ => None,
    }
}

fn surges(point: u8) -> impl Iterator<Item = SummonLocation> {
    [
        (-2056.41, -2144.01, 20.59, 5.70),
        (-2050.17, -2140.02, 19.54, 5.17),
    ]
    .into_iter()
    .filter(move |_| point == 9)
    .map(|(x, y, z, orientation)| SummonLocation {
        x,
        y,
        z,
        orientation,
        lifetime_ms: 600_000,
        despawn: SummonDespawn::TimedOrCorpse,
    })
}

pub(super) fn reached(ctx: &ReducerContext, unit: &WorldEntity, player: u64, point: u8) {
    let say = |text| dialogue::say_by_guid(ctx, unit.guid, text);
    if unit.entry == PROFESSOR {
        if !ctx
            .db
            .game_world_entity()
            .guid()
            .find(player)
            .is_some_and(|u| u.map_id == unit.map_id && u.instance_id == unit.instance_id)
        {
            return;
        }
        for at in surges(point) {
            match super::place_temporary_summon(ctx, unit, 2776, at) {
                Ok(guid) => {
                    crate::combat::arm_creature_engagement(ctx, guid, unit.guid, true);
                }
                Err(error) => spacetimedb::log::warn!("Vengeful Surge: {error}"),
            }
        }
        match point {
            4 => say_to(ctx, unit.guid, 846, player),
            5 => say_to(ctx, unit.guid, 847, player),
            8 => say(848),
            10 => say_to(ctx, unit.guid, 849, player),
            11 => say_to(ctx, unit.guid, 850, player),
            19 => say_to(ctx, unit.guid, 851, player),
            20 => {
                say(889);
                say_to(ctx, unit.guid, 890, player);
            }
            _ => {}
        }
    } else {
        match point {
            9 => say(817),
            16 => {
                say(818);
                say(819);
            }
            17 => say(821),
            18 => {
                say(822);
                super::melizza::face(ctx, unit, player);
            }
            33 => {
                say(892);
                if let Some(quae) = ctx
                    .db
                    .game_world_entity()
                    .by_entry()
                    .filter(2712u32)
                    .filter(|u| {
                        !u.dead && u.map_id == unit.map_id && u.instance_id == unit.instance_id
                    })
                    .map(|u| (crate::world::distance_sq(ctx, unit, &u), u.guid))
                    .filter(|(distance, _)| *distance <= 100.)
                    .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)))
                {
                    say_to(ctx, unit.guid, 891, quae.1);
                    super::melizza::face(ctx, unit, quae.1);
                }
            }
            _ => {}
        }
    }
    if let Some(quest) = credit(unit.entry, point) {
        crate::quest::group_event_happened(ctx, player, unit, quest);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn professor_ambush_precedes_the_run_and_credit_at_the_last_stop() {
        let (path, faction) = route(PROFESSOR, 665).unwrap();
        assert_eq!(faction, 113);
        assert_eq!(path[9].1, 20_000);
        assert_eq!((0..21).flat_map(surges).count(), 2);
        assert_eq!(surges(9).count(), 2);
        assert!(!running(PROFESSOR, 11));
        assert!(running(PROFESSOR, 12));
        assert_eq!(path.len(), 21);
        assert_eq!(credit(PROFESSOR, 19), None);
        assert_eq!(credit(PROFESSOR, 20), Some(665));
    }

    #[test]
    fn kinelory_keeps_her_faction_and_credits_after_handing_over_the_pack() {
        assert!(route(KINELORY, 665).is_none());
        let (path, faction) = route(KINELORY, 660).unwrap();
        assert_eq!(faction, 0);
        assert_eq!(path.len(), 35);
        assert!(!running(KINELORY, 18));
        assert!(running(KINELORY, 19));
        assert_eq!(credit(KINELORY, 33), None);
        assert_eq!(credit(KINELORY, 34), Some(660));
    }
}
