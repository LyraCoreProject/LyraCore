//! Torek's Assault (vMaNGOS ashenvale.cpp, npc_torek).
use super::{
    eventai::mobility::SummonDespawn,
    ignatz::{self, say_to, Route},
    presentation::apply_relay_faction,
    SummonLocation,
};
use crate::{game_world_entity, world, WorldEntity};
use spacetimedb::ReducerContext;

pub(super) const ENTRY: u32 = 12858;
const QUEST: u32 = 6544;
const ORGRIMMAR: u32 = 1174;
const SPLINTERTREE_RAIDER: u32 = 12859;

// script_waypoint starts at zero. The last two stops are nearly coincident.
const PATH: Route = &[
    ((1782.63, -2241.11, 109.73), 5000),
    ((1788.88, -2240.17, 111.71), 0),
    ((1797.49, -2238.11, 112.31), 0),
    ((1803.83, -2232.77, 111.22), 0),
    ((1806.65, -2217.83, 107.36), 0),
    ((1811.81, -2208.01, 107.45), 0),
    ((1820.85, -2190.82, 100.49), 0),
    ((1829.6, -2177.49, 96.44), 0),
    ((1837.98, -2164.19, 96.71), 0),
    ((1839.99, -2149.29, 96.78), 0),
    ((1835.14, -2134.98, 96.8), 0),
    ((1823.57, -2118.27, 97.43), 0),
    ((1814.99, -2110.35, 98.38), 0),
    ((1806.6, -2103.09, 99.19), 0),
    ((1798.27, -2095.77, 100.04), 0),
    ((1783.59, -2079.92, 100.81), 0),
    ((1776.79, -2069.48, 101.77), 0),
    ((1776.82, -2054.59, 109.82), 0),
    ((1776.88, -2047.56, 109.83), 0),
    ((1776.86, -2036.55, 109.83), 0),
    ((1776.9, -2024.56, 109.83), 0),
    ((1776.87, -2028.31, 109.83), 60000),
    ((1776.9, -2028.3, 109.83), 0),
];

pub(super) fn route(entry: u32, quest: u32) -> Option<(Route, u32)> {
    ((entry, quest) == (ENTRY, QUEST)).then_some((PATH, ORGRIMMAR))
}

fn raiders(ctx: &ReducerContext, unit: &WorldEntity) -> Vec<u64> {
    ctx.db
        .game_world_entity()
        .by_entry()
        .filter(SPLINTERTREE_RAIDER)
        .filter(|u| {
            !u.dead
                && crate::helpers::in_same_partition(u, unit.map_id, unit.instance_id)
                && world::distance_sq(ctx, unit, u) <= 40.0 * 40.0
        })
        .map(|u| u.guid)
        .collect()
}

pub(super) fn start(ctx: &ReducerContext, unit: &WorldEntity, player: u64) {
    say_to(ctx, unit.guid, 8284, player);
    for guid in raiders(ctx, unit) {
        let _ = apply_relay_faction(ctx, guid, ORGRIMMAR, false);
    }
}

fn dismiss_raiders(ctx: &ReducerContext, unit: &WorldEntity) {
    for guid in raiders(ctx, unit) {
        ignatz::disappear(ctx, guid);
    }
}

pub(super) fn died(ctx: &ReducerContext, actor: u64) {
    if let Some(unit) = ctx.db.game_world_entity().guid().find(actor) {
        dismiss_raiders(ctx, &unit);
    }
    ignatz::died(ctx, actor);
}

fn defenders() -> [(u32, SummonLocation); 3] {
    [
        (12860, 1776.73, -2049.06, 1.54),
        (12896, 1774.64, -2049.41, 1.40),
        (12897, 1778.73, -2049.50, 1.67),
    ]
    .map(|(entry, x, y, orientation)| {
        (
            entry,
            SummonLocation {
                x,
                y,
                z: 109.83,
                orientation,
                lifetime_ms: 25_000,
                despawn: SummonDespawn::TimedOrDead,
            },
        )
    })
}

#[derive(Debug, PartialEq)]
enum Cue {
    Say(u32),
    Ambush,
    Victory,
    Dismiss,
}

fn arrival(point: u8) -> Option<Cue> {
    match point {
        1 => Some(Cue::Say(8278)),
        8 => Some(Cue::Say(8282)),
        19 => Some(Cue::Ambush),
        20 => Some(Cue::Victory),
        21 => Some(Cue::Say(8281)),
        22 => Some(Cue::Dismiss),
        _ => None,
    }
}

pub(super) fn reached(ctx: &ReducerContext, unit: &WorldEntity, player: u64, point: u8) {
    match arrival(point) {
        Some(Cue::Say(text)) => say_to(ctx, unit.guid, text, player),
        Some(Cue::Ambush) => {
            for (entry, location) in defenders() {
                match super::place_temporary_summon(ctx, unit, entry, location) {
                    Ok(guid) => {
                        crate::combat::arm_creature_engagement(ctx, guid, unit.guid, false);
                    }
                    Err(error) => spacetimedb::log::warn!("Torek's defender {entry}: {error}"),
                }
            }
        }
        Some(Cue::Victory) => {
            say_to(ctx, unit.guid, 8280, player);
            crate::quest::group_event_happened(ctx, player, unit, QUEST);
        }
        Some(Cue::Dismiss) => dismiss_raiders(ctx, unit),
        None => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn torek_credits_at_20_then_waits_a_minute_before_dismissing_raiders() {
        assert!(route(12859, 6544).is_none());
        assert!(route(12858, 6482).is_none());
        let (path, faction) = route(12858, 6544).unwrap();
        assert_eq!(faction, 1174);
        assert_eq!(path.len(), 23);
        assert_eq!(path[0].1, 5000);
        assert_eq!(path[19].0, (1776.86, -2036.55, 109.83));
        assert_eq!(path[20].0, (1776.9, -2024.56, 109.83));
        let cues: Vec<_> = path
            .iter()
            .enumerate()
            .filter_map(|(i, &(_, wait))| arrival(i as u8).map(|cue| (i, cue, wait)))
            .collect();
        assert_eq!(
            cues,
            [
                (1, Cue::Say(8278), 0),
                (8, Cue::Say(8282), 0),
                (19, Cue::Ambush, 0),
                (20, Cue::Victory, 0),
                (21, Cue::Say(8281), 60_000),
                (22, Cue::Dismiss, 0),
            ]
        );
    }

    #[test]
    fn torek_summons_duriel_and_both_silverwing_defenders_for_25_seconds() {
        let wave = defenders();
        assert_eq!(
            wave.map(|(entry, at)| (entry, at.x, at.y, at.orientation)),
            [
                (12860, 1776.73, -2049.06, 1.54),
                (12896, 1774.64, -2049.41, 1.40),
                (12897, 1778.73, -2049.50, 1.67),
            ]
        );
        for (_, at) in wave {
            assert_eq!(at.z, 109.83);
            assert_eq!(at.lifetime_ms, 25_000);
            assert_eq!(at.despawn, SummonDespawn::TimedOrDead);
        }
    }
}
