//! Chasing A-Me 01 (ungoro_crater.cpp, npc_ame01).
use super::{
    eventai::RelayFlagOperation,
    ignatz::{game_ignatz_escort, Route, Waypoint},
    presentation::{apply_relay_stand_state, apply_relay_unit_flags},
};
use crate::{encounter::dungeons::dialogue, game_melee_attack, game_world_entity, WorldEntity};
use lyracore_shared::constants::unit_flags::IMMUNE_TO_NPC;
use spacetimedb::{rand::Rng, ReducerContext};

pub(super) const ENTRY: u32 = 9623;
const QUEST: u32 = 4245;

// script_waypoint by pointid. Two more legs follow group credit.
const PATH: [Waypoint; 40] = [
    ((-6383.07, -1964.37, -258.709), 0),
    ((-6393.65, -1949.57, -261.449), 0),
    ((-6397.85, -1931.1, -263.366), 0),
    ((-6397.5, -1921.47, -263.876), 0),
    ((-6389.63, -1910.0, -259.601), 0),
    ((-6380.07, -1905.45, -255.858), 0),
    ((-6373.44, -1900.28, -254.774), 0),
    ((-6372.87, -1893.5, -255.678), 0),
    ((-6379.73, -1877.63, -259.654), 0),
    ((-6380.26, -1871.14, -260.617), 0),
    ((-6373.83, -1855.62, -259.566), 0),
    ((-6368.82, -1847.77, -259.246), 0),
    ((-6370.9, -1835.04, -260.212), 0),
    ((-6376.59, -1821.59, -260.856), 0),
    ((-6381.93, -1810.43, -266.18), 0),
    ((-6396.71, -1807.12, -269.329), 0),
    ((-6400.27, -1795.05, -269.744), 0),
    ((-6402.68, -1747.51, -272.961), 0),
    ((-6397.0, -1710.05, -273.719), 0),
    ((-6388.11, -1676.33, -272.133), 5000),
    ((-6370.71, -1638.64, -272.031), 0),
    ((-6366.71, -1592.65, -272.201), 0),
    ((-6333.87, -1534.6, -270.493), 0),
    ((-6305.36, -1477.91, -269.518), 0),
    ((-6311.59, -1419.02, -267.622), 0),
    ((-6330.01, -1400.06, -266.425), 0),
    ((-6356.02, -1392.61, -267.123), 0),
    ((-6370.86, -1386.18, -270.218), 0),
    ((-6381.53, -1369.78, -272.11), 0),
    ((-6405.38, -1321.52, -271.699), 0),
    ((-6406.58, -1307.57, -271.802), 0),
    ((-6386.33, -1286.85, -272.074), 0),
    ((-6364.25, -1264.71, -269.075), 0),
    ((-6343.64, -1239.84, -268.364), 0),
    ((-6335.57, -1202.45, -271.515), 0),
    ((-6325.62, -1184.46, -270.461), 0),
    ((-6317.8, -1177.67, -269.792), 0),
    ((-6303.02, -1180.25, -269.332), 0),
    ((-6301.98, -1184.79, -269.371), 1000),
    ((-6297.58, -1186.41, -268.962), 5000),
];

pub(super) fn route(entry: u32, quest: u32) -> Option<(Route, u32)> {
    (entry == ENTRY && quest == QUEST).then_some((&PATH, 113))
}

pub(super) fn start(ctx: &ReducerContext, actor: u64) {
    let _ = apply_relay_stand_state(ctx, actor, 0);
    let _ = apply_relay_unit_flags(ctx, actor, IMMUNE_TO_NPC, RelayFlagOperation::Remove);
}

fn stop(point: u8) -> Option<(u32, bool)> {
    match point {
        0 => Some((5062, false)),
        19 => Some((5063, false)),
        37 => Some((5156, true)),
        _ => None,
    }
}

pub(super) fn reached(ctx: &ReducerContext, unit: &WorldEntity, player: u64, point: u8) {
    if let Some((text, credit)) = stop(point) {
        dialogue::say_by_guid(ctx, unit.guid, text);
        if credit {
            crate::quest::group_event_happened(ctx, player, unit, QUEST);
        }
    }
}

fn warns(is_player: bool, target: u64, owner_victim: Option<u64>) -> bool {
    !is_player && owner_victim != Some(target)
}

pub(super) fn combat_changed(ctx: &ReducerContext, unit: &WorldEntity, target: Option<u64>) {
    let Some(row) = ctx.db.game_ignatz_escort().actor().find(unit.guid) else {
        return;
    };
    if row.life != super::current_life_seq(ctx, unit.guid) {
        return;
    }
    let Some(target) = target else {
        // Returning home reloads the sleeping spawn pose even during the escort.
        let _ = apply_relay_stand_state(ctx, unit.guid, 0);
        return;
    };
    let entities = ctx.db.game_world_entity();
    if !entities.guid().find(row.player).is_some_and(|owner| {
        crate::helpers::in_same_partition(&owner, unit.map_id, unit.instance_id)
    }) {
        return;
    }
    let Some(attacker) = entities.guid().find(target) else {
        return;
    };
    let victim = ctx
        .db
        .game_melee_attack()
        .attacker_guid()
        .find(row.player)
        .map(|attack| attack.target_guid);
    if warns(attacker.is_player(), target, victim) {
        let lines = [5158, 5159, 5157];
        let text = lines[ctx.rng().gen_range(0..lines.len())];
        dialogue::say_by_guid(ctx, unit.guid, text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ame_credits_at_home_before_the_two_final_legs() {
        assert!(route(ENTRY, 4244).is_none());
        assert!(route(9618, QUEST).is_none());
        let (path, faction) = route(ENTRY, QUEST).unwrap();
        assert_eq!(faction, 113);
        assert_eq!(path.len(), 40);
        let stops: Vec<_> = (0..40)
            .filter_map(|point| stop(point).map(|cue| (point, cue)))
            .collect();
        assert_eq!(
            stops,
            [(0, (5062, false)), (19, (5063, false)), (37, (5156, true))]
        );
        assert_eq!(path[19].1, 5000);
        assert_eq!(path[37], ((-6303.02, -1180.25, -269.332), 0));
        assert_eq!(path[38].1, 1000);
        assert_eq!(path[39].1, 5000);
    }

    #[test]
    fn ame_ignores_players_and_the_escort_owners_victim() {
        assert!(!warns(true, 7, None));
        assert!(!warns(false, 7, Some(7)));
        assert!(warns(false, 7, Some(8)));
        assert!(warns(false, 7, None));
    }
}
