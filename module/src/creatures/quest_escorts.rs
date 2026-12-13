//! Galen's Escape, Therylune's Escape and Return to Vahlarriel.
use super::{
    eventai::{movement::apply_relay_facing, RelayFlagOperation},
    ignatz::{game_ignatz_escort, say_to, Route},
    presentation::{apply_relay_stand_state, apply_relay_unit_flags},
};
use crate::{
    encounter::dungeons::dialogue, game_gameobject, game_gameobject_template, WorldEntity,
};
use lyracore_shared::constants::unit_flags::IMMUNE_TO_NPC;
use spacetimedb::ReducerContext;

pub(super) const GALEN: u32 = 5391;
pub(super) const THERYLUNE: u32 = 3584;
pub(super) const DALINDA: u32 = 5644;
const GALENS_ESCAPE: u32 = 1393;
const THERYLUNES_ESCAPE: u32 = 945;
const RETURN_TO_VAHLARRIEL: u32 = 1440;
const CAGE: u32 = 37118;

// script_waypoint in pointid order. Keep Galen's identical points 18 and 19.
const GALEN_PATH: Route = &[
    ((-9901.12, -3727.29, 22.11), 3000),
    ((-9909.27, -3727.81, 23.25), 0),
    ((-9935.25, -3729.02, 22.11), 0),
    ((-9945.83, -3719.34, 21.68), 0),
    ((-9963.41, -3710.18, 21.71), 0),
    ((-9972.75, -3690.13, 21.68), 0),
    ((-9989.7, -3669.67, 21.67), 0),
    ((-9989.21, -3647.76, 23.0), 0),
    ((-9992.27, -3633.74, 21.67), 0),
    ((-10002.3, -3611.67, 22.26), 0),
    ((-9999.25, -3586.33, 21.85), 0),
    ((-10006.5, -3571.99, 21.67), 0),
    ((-10014.3, -3545.24, 21.67), 0),
    ((-10018.9, -3525.03, 21.68), 0),
    ((-10030.2, -3514.77, 21.67), 0),
    ((-10045.1, -3501.49, 21.67), 0),
    ((-10052.9, -3479.13, 21.67), 0),
    ((-10060.7, -3460.31, 21.67), 0),
    ((-10074.7, -3436.85, 20.97), 0),
    ((-10074.7, -3436.85, 20.97), 0),
    ((-10072.9, -3408.92, 20.43), 15000),
    ((-10108.0, -3406.05, 22.06), 0),
];
const THERYLUNE_PATH: Route = &[
    ((4520.4, 420.235, 33.5284), 2000),
    ((4512.26, 408.881, 32.9308), 0),
    ((4507.94, 396.47, 32.9476), 0),
    ((4507.53, 383.781, 32.995), 0),
    ((4512.1, 374.02, 33.166), 0),
    ((4519.75, 373.241, 33.1574), 0),
    ((4592.41, 369.127, 31.4893), 0),
    ((4598.55, 364.801, 31.4947), 0),
    ((4602.76, 357.649, 32.9265), 0),
    ((4597.88, 352.629, 34.0317), 0),
    ((4590.23, 350.9, 36.2977), 0),
    ((4581.5, 348.254, 38.3878), 0),
    ((4572.05, 348.059, 42.3539), 0),
    ((4564.75, 344.041, 44.2463), 0),
    ((4556.63, 341.003, 47.6755), 0),
    ((4554.38, 334.968, 48.8003), 0),
    ((4557.63, 329.783, 49.9532), 0),
    ((4563.32, 316.829, 53.2409), 0),
    ((4566.09, 303.127, 55.0396), 0),
    ((4561.65, 295.456, 57.0984), 4000),
    ((4551.03, 293.333, 57.1534), 2000),
];
const DALINDA_PATH: Route = &[
    ((-339.679, 1752.04, 139.482), 0),
    ((-328.957, 1734.95, 139.327), 0),
    ((-338.29, 1731.36, 139.327), 0),
    ((-350.747, 1731.12, 139.338), 0),
    ((-365.064, 1739.04, 139.376), 0),
    ((-371.105, 1746.03, 139.374), 0),
    ((-383.141, 1738.62, 138.93), 0),
    ((-390.445, 1733.98, 136.353), 0),
    ((-401.368, 1726.77, 131.071), 0),
    ((-416.016, 1721.19, 129.807), 0),
    ((-437.139, 1709.82, 126.342), 0),
    ((-455.83, 1695.61, 119.305), 0),
    ((-459.862, 1687.92, 116.059), 0),
    ((-463.565, 1679.1, 111.653), 0),
    ((-461.485, 1670.94, 109.033), 0),
    ((-471.786, 1647.34, 102.862), 0),
    ((-477.146, 1625.69, 98.342), 0),
    ((-475.815, 1615.81, 97.07), 0),
    ((-474.329, 1590.01, 94.4982), 0),
];

pub(super) fn route(entry: u32, quest: u32) -> Option<(Route, u32)> {
    match (entry, quest) {
        (GALEN, GALENS_ESCAPE) => Some((GALEN_PATH, 495)),
        (THERYLUNE, THERYLUNES_ESCAPE) => Some((THERYLUNE_PATH, 79)),
        (DALINDA, RETURN_TO_VAHLARRIEL) => Some((DALINDA_PATH, 10)),
        _ => None,
    }
}

pub(super) fn spawn(ctx: &ReducerContext, actor: u64) {
    let _ = apply_relay_unit_flags(ctx, actor, IMMUNE_TO_NPC, RelayFlagOperation::Add);
}

pub(super) fn start(ctx: &ReducerContext, unit: &WorldEntity, player: u64) {
    match unit.entry {
        GALEN => dialogue::say_by_guid(ctx, unit.guid, 1854),
        THERYLUNE | DALINDA => {
            if unit.entry == THERYLUNE {
                say_to(ctx, unit.guid, 1189, player);
            } else {
                let _ = apply_relay_stand_state(ctx, unit.guid, 0);
            }
            let _ =
                apply_relay_unit_flags(ctx, unit.guid, IMMUNE_TO_NPC, RelayFlagOperation::Remove);
        }
        _ => {}
    }
}

pub(super) fn aggro(ctx: &ReducerContext, actor: u64, target: u64) {
    if ctx
        .db
        .game_ignatz_escort()
        .actor()
        .find(actor)
        .is_some_and(|row| {
            row.quest == GALENS_ESCAPE && row.life == super::current_life_seq(ctx, actor)
        })
    {
        say_to(
            ctx,
            actor,
            if ctx.random::<bool>() { 1628 } else { 1629 },
            target,
        );
    }
}

// The one cage is within interaction distance of both the spawn and point zero.
fn cage(ctx: &ReducerContext, unit: &WorldEntity, open: bool) {
    let objects =
        ctx.db
            .game_gameobject()
            .by_template_scope()
            .filter((CAGE, unit.map_id, unit.instance_id));
    let at = crate::world::position(ctx, unit);
    let Some(door) = crate::gameobject::nearest_object(objects, [at.x, at.y, at.z], 5.) else {
        return;
    };
    if open {
        if let Some(template) = ctx.db.game_gameobject_template().entry().find(CAGE) {
            crate::gameobject::use_door_or_button(ctx, door, &template);
        }
    } else {
        let _ =
            crate::gameobject::reset_from_relay_in(ctx, (unit.map_id, unit.instance_id), door.guid);
    }
}

// WaypointStart runs once when the previous wait expires, even if movement retries.
pub(super) fn depart(ctx: &ReducerContext, unit: &WorldEntity, next: u8) {
    match (unit.entry, next) {
        (GALEN, 0) => {
            let _ =
                apply_relay_unit_flags(ctx, unit.guid, IMMUNE_TO_NPC, RelayFlagOperation::Remove);
            cage(ctx, unit, true);
        }
        (GALEN, 21) => {
            let _ = apply_relay_unit_flags(ctx, unit.guid, IMMUNE_TO_NPC, RelayFlagOperation::Add);
            dialogue::say_by_guid(ctx, unit.guid, 1856);
        }
        _ => {}
    }
}

pub(super) fn running(entry: u32, next: u8) -> bool {
    matches!((entry, next), (GALEN, 21) | (THERYLUNE, 20))
}

fn credit(entry: u32, index: u8) -> Option<u32> {
    match (entry, index) {
        (GALEN, 20) => Some(GALENS_ESCAPE),
        (THERYLUNE, 17) => Some(THERYLUNES_ESCAPE),
        // Dalinda's script_waypoint IDs start at 1. Index 17 is point 18.
        (DALINDA, 17) => Some(RETURN_TO_VAHLARRIEL),
        _ => None,
    }
}

pub(super) fn reached(ctx: &ReducerContext, unit: &WorldEntity, player: u64, point: u8) {
    match (unit.entry, point) {
        (GALEN, 0) => cage(ctx, unit, false),
        (GALEN, 20) => {
            let _ = apply_relay_facing(ctx, unit.guid, Some(player));
            say_to(ctx, unit.guid, 1855, player);
            say_to(ctx, unit.guid, 2076, player);
        }
        (THERYLUNE, 19) => say_to(ctx, unit.guid, 1188, player),
        _ => {}
    }
    if let Some(quest) = credit(unit.entry, point) {
        crate::quest::group_event_happened(ctx, player, unit, quest);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escorts_credit_once_at_the_source_waypoint_before_the_route_ends() {
        for (entry, quest, faction, len, index, at) in [
            (5391, 1393, 495, 22, 20, (-10072.9, -3408.92, 20.43)),
            (3584, 945, 79, 21, 17, (4563.32, 316.829, 53.2409)),
            (5644, 1440, 10, 19, 17, (-475.815, 1615.81, 97.07)),
        ] {
            let (path, actual) = route(entry, quest).unwrap();
            assert_eq!((actual, path.len()), (faction, len));
            assert_eq!(path[index].0, at);
            let awards: Vec<_> = (0..len)
                .filter_map(|i| credit(entry, i as u8).map(|q| (i, q)))
                .collect();
            assert_eq!(awards, [(index, quest)]);
            assert!(route(entry, quest + 1).is_none());
            assert!(route(entry + 1, quest).is_none());
        }
    }

    #[test]
    fn only_galen_and_therylune_run_after_their_farewells() {
        assert_eq!(GALEN_PATH[18], GALEN_PATH[19]);
        assert_eq!(GALEN_PATH[0].1, 3000);
        assert_eq!(GALEN_PATH[20].1, 15000);
        assert_eq!(THERYLUNE_PATH[0].1, 2000);
        assert_eq!(THERYLUNE_PATH[19].1, 4000);
        assert_eq!(THERYLUNE_PATH[20].1, 2000);
        for next in 0..22 {
            assert_eq!(running(5391, next), next == 21);
            assert_eq!(running(3584, next), next == 20);
            assert!(!running(5644, next));
        }
    }
}
