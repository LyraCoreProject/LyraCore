//! Free From the Hold and The Escape (vMaNGOS the_barrens.cpp).
use super::{
    eventai::{self, mobility::SummonDespawn, RelayFlagOperation},
    ignatz::{say_to, Route},
    presentation::{apply_relay_stand_state, apply_relay_unit_flags, restore_faction},
    SummonLocation,
};
use crate::{encounter::dungeons::dialogue, game_world_entity, WorldEntity};
use lyracore_shared::constants::unit_flags::IMMUNE_TO_NPC;
use spacetimedb::ReducerContext;

pub(super) const GILTHARES: u32 = 3465;
pub(super) const SHREDDER: u32 = 3439;
const FREE_FROM_HOLD: u32 = 898;
const ESCAPE: u32 = 863;

// script_waypoint, indexed by point ID. Wait times start on arrival.
const COAST: Route = &[
    ((-2095.84, -3650.0, 61.716), 0),
    ((-2100.19, -3613.95, 61.604), 0),
    ((-2098.55, -3601.56, 59.154), 0),
    ((-2093.8, -3595.23, 56.658), 0),
    ((-2072.58, -3578.83, 48.844), 0),
    ((-2023.86, -3568.15, 24.636), 0),
    ((-2013.58, -3571.5, 22.203), 0),
    ((-2009.81, -3580.55, 21.791), 0),
    ((-2015.3, -3597.39, 21.76), 0),
    ((-2020.68, -3610.3, 21.759), 0),
    ((-2019.99, -3640.16, 21.759), 0),
    ((-2016.11, -3664.13, 21.758), 0),
    ((-1999.4, -3679.44, 21.316), 0),
    ((-1987.46, -3688.31, 18.495), 0),
    ((-1973.97, -3687.67, 14.996), 0),
    ((-1949.16, -3678.05, 11.293), 0),
    ((-1934.09, -3682.86, 9.897), 30000),
    ((-1935.38, -3682.32, 10.029), 1500),
    ((-1879.04, -3699.5, 6.582), 7500),
    ((-1852.73, -3703.78, 6.875), 0),
    ((-1812.99, -3718.5, 10.572), 0),
    ((-1788.17, -3722.87, 9.663), 0),
    ((-1767.21, -3739.92, 10.082), 0),
    ((-1750.19, -3747.39, 10.39), 0),
    ((-1729.34, -3776.67, 11.779), 0),
    ((-1716.0, -3802.4, 12.618), 0),
    ((-1690.71, -3829.26, 13.905), 0),
    ((-1674.7, -3842.4, 13.872), 0),
    ((-1632.73, -3846.11, 14.401), 0),
    ((-1592.73, -3842.23, 14.981), 0),
    ((-1561.61, -3839.32, 19.118), 0),
    ((-1544.57, -3834.39, 18.761), 0),
    ((-1512.51, -3831.72, 22.914), 0),
    ((-1486.89, -3836.64, 23.964), 0),
    ((-1434.19, -3852.7, 18.843), 0),
    ((-1405.79, -3854.49, 17.276), 0),
    ((-1366.59, -3852.38, 19.273), 0),
    ((-1337.36, -3837.83, 17.352), 2000),
    ((-1299.74, -3810.69, 20.801), 0),
    ((-1277.14, -3782.79, 25.918), 0),
    ((-1263.69, -3781.25, 26.447), 0),
    ((-1243.67, -3786.33, 25.281), 0),
    ((-1221.88, -3784.12, 24.051), 0),
    ((-1204.01, -3775.94, 24.437), 0),
    ((-1181.71, -3768.93, 23.368), 0),
    ((-1156.91, -3751.56, 21.074), 0),
    ((-1138.83, -3741.81, 17.843), 0),
    ((-1080.1, -3738.78, 19.805), 0),
    ((-1069.07, -3735.01, 19.302), 0),
    ((-1061.94, -3724.06, 21.086), 0),
    ((-1053.59, -3697.61, 27.32), 0),
    ((-1044.11, -3690.13, 24.856), 0),
    ((-1040.26, -3690.74, 25.342), 0),
    ((-1028.15, -3688.72, 23.843), 7500),
];

const ESCAPE_PATH: Route = &[
    ((1105.09, -3101.25, 82.706), 1000),
    ((1103.2, -3104.35, 83.113), 1000),
    ((1107.82, -3106.5, 82.739), 1000),
    ((1104.73, -3100.83, 82.747), 1000),
    ((1103.24, -3106.27, 83.133), 1000),
    ((1112.81, -3106.29, 82.32), 1000),
    ((1112.83, -3108.91, 82.377), 1000),
    ((1108.05, -3115.16, 82.894), 0),
    ((1108.36, -3104.37, 82.377), 5000),
    ((1100.31, -3097.54, 83.15), 0),
    ((1100.56, -3082.72, 82.768), 0),
    ((1097.51, -3069.23, 82.206), 0),
    ((1092.96, -3053.11, 82.351), 0),
    ((1094.01, -3036.96, 82.888), 0),
    ((1095.62, -3025.76, 83.392), 0),
    ((1107.66, -3013.53, 85.653), 0),
    ((1119.65, -3006.93, 87.019), 0),
    ((1129.99, -3002.41, 91.232), 7000),
    ((1133.33, -2997.71, 91.675), 1000),
    ((1131.8, -2987.95, 91.976), 1000),
    ((1122.03, -2993.4, 91.536), 0),
    ((1116.61, -2981.92, 92.103), 0),
    ((1102.24, -2994.25, 92.074), 0),
    ((1096.37, -2978.31, 91.873), 0),
    ((1091.97, -2985.92, 91.73), 40000),
];

pub(super) fn route(entry: u32, quest: u32) -> Option<(Route, u32)> {
    match (entry, quest) {
        (GILTHARES, FREE_FROM_HOLD) => Some((COAST, 232)),
        (SHREDDER, ESCAPE) => Some((ESCAPE_PATH, 637)),
        _ => None,
    }
}

pub(super) fn spawn(ctx: &ReducerContext, actor: u64) {
    let _ = apply_relay_unit_flags(ctx, actor, IMMUNE_TO_NPC, RelayFlagOperation::Add);
}

pub(super) fn start(ctx: &ReducerContext, actor: u64, player: u64, quest: u32) {
    if quest == FREE_FROM_HOLD {
        let _ = apply_relay_unit_flags(ctx, actor, IMMUNE_TO_NPC, RelayFlagOperation::Remove);
        let _ = apply_relay_stand_state(ctx, actor, 0);
        say_to(ctx, actor, 1065, player);
    } else {
        dialogue::say_by_guid(ctx, actor, 1031);
    }
}

pub(super) fn aggro(ctx: &ReducerContext, unit: &WorldEntity, target: u64) {
    if !ctx.random::<u32>().is_multiple_of(4)
        || ctx
            .db
            .game_world_entity()
            .guid()
            .find(target)
            .is_none_or(|u| u.is_player())
    {
        return;
    }
    let at = crate::world::position(ctx, unit);
    if crate::terrain::area_id_at_height(ctx, unit.map_id, at.x, at.y, at.z) == Some(391) {
        say_to(ctx, unit.guid, 1072 + ctx.random::<u32>() % 4, target);
    }
}

fn ambush(ctx: &ReducerContext, unit: &WorldEntity) {
    for (index, (x, y, z, orientation)) in [
        (1128.489, -3037.611, 92.701, 1.472),
        (1160.172, -2980.168, 97.313, 3.690),
    ]
    .into_iter()
    .enumerate()
    {
        let location = SummonLocation {
            x,
            y,
            z,
            orientation,
            lifetime_ms: 120_000,
            despawn: SummonDespawn::TimedOutOfCombat,
        };
        let guid = match super::place_temporary_summon(ctx, unit, 3282, location) {
            Ok(guid) => guid,
            Err(error) => {
                spacetimedb::log::warn!("Wizzlecrank mercenary: {error}");
                break;
            }
        };
        crate::combat::arm_creature_engagement(ctx, guid, unit.guid, false);
        if index == 0 {
            dialogue::say_by_guid(ctx, guid, 1040);
        }
    }
}

fn pilot(ctx: &ReducerContext, unit: &WorldEntity) {
    let at = crate::world::position(ctx, unit);
    let location = SummonLocation {
        x: at.x,
        y: at.y,
        z: at.z,
        orientation: 0.,
        lifetime_ms: 180_000,
        despawn: SummonDespawn::Timed,
    };
    match super::place_temporary_summon(ctx, unit, 3451, location) {
        Ok(_) => {
            let _ = apply_relay_stand_state(ctx, unit.guid, 7);
            restore_faction(ctx, unit.guid);
        }
        Err(error) => spacetimedb::log::warn!("Wizzlecrank pilot: {error}"),
    }
    eventai::movement::apply(
        ctx,
        unit.guid,
        eventai::current_definition_revision(ctx, unit.guid),
        eventai::MovementOperation::SetHome(eventai::HomePosition::Reset),
    );
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cue {
    Say(u32),
    Freed,
    Ambush,
    Announce(u32),
    Escape,
}

fn arrival(entry: u32, point: u8) -> Option<Cue> {
    match (entry, point) {
        (GILTHARES, 16) => Some(Cue::Say(1066)),
        (GILTHARES, 17) => Some(Cue::Say(1067)),
        (GILTHARES, 18) => Some(Cue::Say(1068)),
        (GILTHARES, 37) => Some(Cue::Say(1069)),
        (GILTHARES, 47) => Some(Cue::Say(1070)),
        (GILTHARES, 53) => Some(Cue::Freed),
        (SHREDDER, 0) => Some(Cue::Say(1039)),
        (SHREDDER, 17) => Some(Cue::Ambush),
        _ => None,
    }
}

pub(super) fn running(entry: u32, next: u8) -> bool {
    entry == SHREDDER && !(10..18).contains(&next)
}

fn cues(next: u8, before: u64, elapsed: u64) -> impl Iterator<Item = Cue> {
    // WaypointStart fires after the previous stop's wait. The finale
    // plays during the forty-second wait at the last point.
    let lines: &[(u64, Cue)] = match next {
        9 => &[(5001, Cue::Say(1032))],
        18 => &[(7001, Cue::Say(1033))],
        25 => &[
            (1000, Cue::Announce(1043)),
            (6000, Cue::Announce(1041)),
            (11000, Cue::Announce(1044)),
            (16000, Cue::Escape),
        ],
        _ => &[],
    };
    lines
        .iter()
        .filter_map(move |&(when, cue)| (before < when && when <= elapsed).then_some(cue))
}

fn play(ctx: &ReducerContext, unit: &WorldEntity, player: u64, cue: Cue) {
    match cue {
        Cue::Say(text) => say_to(ctx, unit.guid, text, player),
        Cue::Announce(text) => dialogue::say_by_guid(ctx, unit.guid, text),
        Cue::Freed => {
            say_to(ctx, unit.guid, 1071, player);
            crate::quest::group_event_happened(ctx, player, unit, FREE_FROM_HOLD);
        }
        Cue::Ambush => ambush(ctx, unit),
        Cue::Escape => {
            crate::quest::group_event_happened(ctx, player, unit, ESCAPE);
            pilot(ctx, unit);
        }
    }
}

pub(super) fn reached(ctx: &ReducerContext, unit: &WorldEntity, player: u64, point: u8) {
    if let Some(cue) = arrival(unit.entry, point) {
        play(ctx, unit, player, cue);
    }
}

pub(super) fn update(
    ctx: &ReducerContext,
    unit: &WorldEntity,
    player: u64,
    next: u8,
    before: u64,
    elapsed: u64,
) {
    if unit.entry == SHREDDER {
        for cue in cues(next, before, elapsed) {
            play(ctx, unit, player, cue);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gilthares_credits_free_from_the_hold_only_at_ratchet() {
        let (path, faction) = route(3465, 898).unwrap();
        assert_eq!(faction, 232);
        assert!(route(3465, 863).is_none());
        assert_eq!(path.len(), 54);
        assert_eq!(path[53], ((-1028.15, -3688.72, 23.843), 7500));
        assert_eq!(
            (0..54)
                .filter_map(|point| arrival(3465, point).map(|cue| (point, cue)))
                .collect::<Vec<_>>(),
            [
                (16, Cue::Say(1066)),
                (17, Cue::Say(1067)),
                (18, Cue::Say(1068)),
                (37, Cue::Say(1069)),
                (47, Cue::Say(1070)),
                (53, Cue::Freed)
            ]
        );
        assert!((0..54).all(|next| !running(3465, next)));
    }

    #[test]
    fn wizzlecrank_ambush_precedes_the_timed_escape_and_pilot() {
        let (path, faction) = route(3439, 863).unwrap();
        assert_eq!(faction, 637);
        assert!(route(3439, 858).is_none());
        assert_eq!(path.len(), 25);
        assert_eq!(path[24].1, 40000);
        assert!(running(3439, 9));
        assert!(!running(3439, 10));
        assert!(!running(3439, 17));
        assert!(running(3439, 18));
        assert_eq!(
            (0..25)
                .filter_map(|point| arrival(3439, point).map(|cue| (point, cue)))
                .collect::<Vec<_>>(),
            [(0, Cue::Say(1039)), (17, Cue::Ambush)]
        );
        for (next, text) in [(9, 1032), (18, 1033)] {
            let wait = u64::from(path[usize::from(next - 1)].1);
            assert_eq!(cues(next, 0, wait).next(), None);
            assert_eq!(cues(next, wait, wait + 1).next(), Some(Cue::Say(text)));
        }
        assert_eq!(cues(25, 0, 999).next(), None);
        assert_eq!(
            cues(25, 999, 15999).collect::<Vec<_>>(),
            [
                Cue::Announce(1043),
                Cue::Announce(1041),
                Cue::Announce(1044)
            ]
        );
        assert_eq!(cues(25, 15999, 16000).next(), Some(Cue::Escape));
        assert_eq!(cues(25, 16000, 40001).next(), None);
    }
}
