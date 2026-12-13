//! Escorting Erland (vMaNGOS silverpine_forest.cpp).
use super::ignatz::{say_to, Route};
use crate::{encounter::dungeons::dialogue, game_world_entity, world, WorldEntity};
use spacetimedb::ReducerContext;

pub(super) const ENTRY: u32 = 1978;
const QUEST: u32 = 435;
const RANE: u32 = 1950;
const QUINN: u32 = 1951;

// script_waypoint in point order, including the pauses at repeated positions.
const PATH: Route = &[
    ((1406.32, 1083.1, 52.55), 0),
    ((1400.49, 1080.42, 52.5), 0),
    ((1388.48, 1083.1, 52.52), 0),
    ((1370.16, 1084.02, 52.3), 0),
    ((1359.02, 1080.85, 52.46), 0),
    ((1341.43, 1087.39, 52.69), 0),
    ((1321.93, 1090.51, 50.66), 0),
    ((1312.98, 1095.91, 47.49), 0),
    ((1301.09, 1102.94, 47.76), 0),
    ((1297.73, 1106.35, 50.18), 0),
    ((1295.49, 1124.32, 50.49), 0),
    ((1294.84, 1137.25, 51.75), 0),
    ((1292.89, 1158.99, 52.65), 0),
    ((1290.75, 1168.67, 52.56), 2000),
    ((1287.12, 1203.49, 52.66), 5000),
    ((1288.3, 1203.89, 52.68), 5000),
    ((1288.3, 1203.89, 52.68), 5000),
    ((1290.72, 1207.44, 52.69), 0),
    ((1297.5, 1207.18, 53.74), 0),
    ((1301.32, 1220.9, 53.74), 0),
    ((1298.55, 1220.43, 53.74), 0),
    ((1297.38, 1212.87, 58.51), 0),
    ((1297.8, 1210.04, 58.51), 0),
    ((1305.01, 1206.1, 58.51), 0),
    ((1310.51, 1207.36, 58.51), 5000),
    ((1312.59, 1207.21, 58.51), 5000),
    ((1312.59, 1207.21, 58.51), 30000),
];

pub(super) fn route(entry: u32, quest: u32) -> Option<(Route, u32)> {
    ((entry, quest) == (ENTRY, QUEST)).then_some((PATH, 232))
}

pub(super) fn start(ctx: &ReducerContext, actor: u64) {
    dialogue::say_by_guid(ctx, actor, 481);
}

pub(super) fn aggro(ctx: &ReducerContext, actor: u64, target: u64) {
    let text = [543, 544, 541][(ctx.random::<u32>() % 3) as usize];
    say_to(ctx, actor, text, target);
}

#[derive(Debug, PartialEq, Eq)]
enum Cue {
    Warn,
    Complete,
    Say(u32),
    Reply(u32, u32),
}

fn arrival(point: u8) -> Option<Cue> {
    match point {
        // WaypointReached uses 0 despite the script_waypoint comment at 1.
        0 => Some(Cue::Warn),
        13 => Some(Cue::Complete),
        14 => Some(Cue::Reply(RANE, 534)),
        15 => Some(Cue::Say(535)),
        16 => Some(Cue::Say(536)),
        24 => Some(Cue::Say(537)),
        25 => Some(Cue::Reply(QUINN, 539)),
        26 => Some(Cue::Say(538)),
        _ => None,
    }
}

pub(super) fn reached(ctx: &ReducerContext, unit: &WorldEntity, player: u64, point: u8) {
    match arrival(point) {
        Some(Cue::Warn) => say_to(ctx, unit.guid, 482, player),
        Some(Cue::Complete) => {
            say_to(ctx, unit.guid, 484, player);
            crate::quest::group_event_happened(ctx, player, unit, QUEST);
        }
        Some(Cue::Say(text)) => dialogue::say_by_guid(ctx, unit.guid, text),
        Some(Cue::Reply(entry, text)) => {
            // Both speakers have a single stationary spawn beside their stop.
            let at = world::position(ctx, unit);
            if let Some(speaker) = ctx
                .db
                .game_world_entity()
                .by_entry()
                .filter(entry)
                .find(|u| {
                    !u.dead
                        && crate::helpers::in_same_partition(u, unit.map_id, unit.instance_id)
                        && at.dist_sq(&world::position(ctx, u)) <= 30. * 30.
                })
            {
                dialogue::say_to(ctx, speaker, text, unit.guid);
            }
        }
        None => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn erland_credits_only_at_point_13_before_rane_and_quinn_reply() {
        assert!(route(1950, 435).is_none());
        assert!(route(1978, 436).is_none());
        let (path, faction) = route(1978, 435).unwrap();
        assert_eq!(faction, 232);
        assert_eq!(path.len(), 27);
        assert_eq!(path[13], ((1290.75, 1168.67, 52.56), 2000));
        let cues: Vec<_> = path
            .iter()
            .enumerate()
            .filter_map(|(i, &(_, wait))| arrival(i as u8).map(|cue| (i, cue, wait)))
            .collect();
        assert_eq!(
            cues,
            [
                (0, Cue::Warn, 0),
                (13, Cue::Complete, 2000),
                (14, Cue::Reply(1950, 534), 5000),
                (15, Cue::Say(535), 5000),
                (16, Cue::Say(536), 5000),
                (24, Cue::Say(537), 5000),
                (25, Cue::Reply(1951, 539), 5000),
                (26, Cue::Say(538), 30000),
            ]
        );
    }
}
