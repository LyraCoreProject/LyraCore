//! Precarious Predicament (burning_steppes.cpp, npc_grark_lorkrub).
use super::{
    eventai::{
        mobility::{self, SummonDespawn},
        RelayFlagOperation,
    },
    ignatz::{self, game_ignatz_escort, IgnatzEscort, Route, Waypoint},
    presentation::{apply_relay_faction, apply_relay_stand_state, apply_relay_unit_flags},
    CreatureReactState, SummonLocation,
};
use crate::{combat, encounter::dungeons::dialogue, game_world_entity, WorldEntity};
use lyracore_shared::constants::unit_flags::NOT_SELECTABLE;
use spacetimedb::ReducerContext;

pub(crate) const ENTRY: u32 = 9520;
const QUEST: u32 = 4121;

// script_waypoint starts at one. After arrival row.next equals the source pointid.
const PATH: [Waypoint; 46] = [
    ((-7699.62, -1444.29, 139.87), 4000),
    ((-7670.67, -1458.25, 140.74), 0),
    ((-7675.26, -1465.58, 140.74), 0),
    ((-7685.84, -1472.66, 140.75), 0),
    ((-7700.08, -1473.41, 140.79), 0),
    ((-7712.55, -1470.19, 140.79), 0),
    ((-7717.27, -1481.7, 140.72), 5000),
    ((-7726.23, -1500.78, 132.99), 0),
    ((-7744.61, -1531.61, 132.69), 0),
    ((-7763.08, -1536.22, 131.93), 0),
    ((-7815.32, -1522.61, 134.16), 0),
    ((-7850.26, -1516.87, 138.17), 0),
    ((-7850.26, -1516.87, 138.17), 3000),
    ((-7881.01, -1508.49, 142.37), 0),
    ((-7888.91, -1458.09, 144.79), 0),
    ((-7889.18, -1430.21, 145.31), 0),
    ((-7900.53, -1427.01, 150.26), 0),
    ((-7904.15, -1429.91, 150.27), 0),
    ((-7921.48, -1425.47, 140.54), 0),
    ((-7941.43, -1413.1, 134.35), 0),
    ((-7964.85, -1367.45, 132.99), 0),
    ((-7989.95, -1319.12, 133.71), 0),
    ((-8010.43, -1270.23, 133.42), 0),
    ((-8025.62, -1243.78, 133.91), 0),
    ((-8025.62, -1243.78, 133.91), 3000),
    ((-8015.22, -1196.98, 146.76), 0),
    ((-7994.68, -1151.38, 160.7), 0),
    ((-7970.91, -1132.81, 170.16), 0),
    ((-7927.59, -1122.79, 185.86), 0),
    ((-7897.67, -1126.67, 194.32), 0),
    ((-7897.67, -1126.67, 194.32), 3000),
    ((-7864.11, -1135.98, 203.29), 0),
    ((-7837.31, -1137.73, 209.63), 0),
    ((-7808.72, -1134.9, 214.84), 0),
    ((-7786.85, -1127.24, 214.84), 0),
    ((-7746.58, -1125.16, 215.08), 5000),
    ((-7746.41, -1103.62, 215.62), 0),
    ((-7740.25, -1090.51, 216.69), 0),
    ((-7730.97, -1085.55, 217.12), 0),
    ((-7697.89, -1089.43, 217.62), 0),
    ((-7679.3, -1059.15, 220.09), 0),
    ((-7661.39, -1038.24, 226.24), 0),
    ((-7634.49, -1020.96, 234.3), 0),
    ((-7596.22, -1013.16, 244.03), 0),
    ((-7556.53, -1021.74, 253.21), 2000),
    ((-7556.53, -1021.74, 253.21), 0),
];

pub(super) fn route(entry: u32, quest: u32) -> Option<(Route, u32)> {
    (entry == ENTRY && quest == QUEST).then_some((&PATH, 0))
}

pub(super) fn escorting(ctx: &ReducerContext, guid: u64) -> bool {
    ctx.db
        .game_ignatz_escort()
        .actor()
        .find(guid)
        .is_some_and(|row| row.quest == QUEST && row.life == super::current_life_seq(ctx, guid))
}

pub(super) fn start(ctx: &ReducerContext, actor: u64) {
    let _ = mobility::set_react_state(ctx, actor, CreatureReactState::Defensive);
}

pub(super) fn aggro(ctx: &ReducerContext, actor: u64) {
    if !escorting(ctx, actor) {
        dialogue::say_by_guid(ctx, actor, 4927);
    }
}

fn submits(health: u32, maximum: u32) -> bool {
    health > 0 && health <= maximum / 4
}

pub(crate) fn capture(ctx: &ReducerContext, target: u64) -> bool {
    let Some(unit) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(target)
        .filter(|u| u.entry == ENTRY && !u.dead)
    else {
        return false;
    };
    if submits(unit.health, unit.max_health) {
        dialogue::say_by_guid(ctx, target, 4918);
        let _ = apply_relay_faction(ctx, target, 85, false);
        combat::swing::evade_one(ctx, target);
    }
    true
}

type Spawn = (u32, f32, f32, f32, f32);

fn summons(point: u8) -> &'static [Spawn] {
    match point {
        12 => &[
            (9522, -7844.3, -1521.6, 139.2, 0.0),
            (9522, -7860.4, -1507.8, 141.0, 6.0),
            (9605, -7845.6, -1508.1, 138.8, 6.1),
            (9605, -7859.8, -1521.8, 139.2, 6.2),
        ],
        24 => &[
            (9522, -8035.3, -1222.2, 135.5, 5.1),
            (7042, -8037.5, -1216.9, 135.8, 5.1),
            (9522, -8009.5, -1222.1, 139.2, 3.9),
            (7042, -8007.1, -1219.4, 140.1, 3.9),
        ],
        28 => &[
            (7046, -7900.1, -1133.14, 193.98, 3.0),
            (7046, -7898.8, -1125.1, 193.9, 3.0),
            (7046, -7895.6, -1119.5, 194.5, 3.1),
        ],
        45 => &[
            (9538, -7532.3, -1029.4, 258.0, 2.7),
            (9539, -7532.8, -1032.9, 258.2, 2.5),
        ],
        _ => &[],
    }
}

fn attack(ctx: &ReducerContext, guid: u64, player: u64) {
    if guid != 0
        && ctx
            .db
            .game_world_entity()
            .guid()
            .find(guid)
            .is_some_and(|u| !u.dead)
    {
        combat::arm_creature_engagement(ctx, guid, player, false);
    }
}

pub(super) fn reached(ctx: &ReducerContext, unit: &WorldEntity, row: &mut IgnatzEscort) {
    let point = row.next;
    let text = match point {
        1 => 4903,
        7 => 4904,
        12 => 4905,
        24 => 4907,
        28 => 0,
        30 => 4909,
        36 => 4912,
        45 => 4913,
        _ => return,
    };
    if text != 0 {
        dialogue::say_by_guid(ctx, unit.guid, text);
    }
    if point == 30 {
        for &guid in row.summons.as_deref().unwrap_or_default() {
            attack(ctx, guid, row.player);
        }
    }
    let group = summons(point);
    if group.is_empty() {
        return;
    }
    let (lifetime_ms, despawn) = if point == 45 {
        (40_000, SummonDespawn::Timed)
    } else {
        (200_000, SummonDespawn::TimedOutOfCombat)
    };
    let mut actors = Vec::with_capacity(group.len());
    for &(entry, x, y, z, orientation) in group {
        let location = SummonLocation {
            x,
            y,
            z,
            orientation,
            lifetime_ms,
            despawn,
        };
        // Keep a failed slot. A missing summon cannot count as a kill or change speakers.
        let guid =
            super::place_temporary_summon(ctx, unit, entry, location).unwrap_or_else(|error| {
                spacetimedb::log::warn!("Grark summon {entry}: {error}");
                0
            });
        actors.push(guid);
        if matches!(point, 12 | 24) {
            attack(ctx, guid, row.player);
        }
    }
    row.summons = Some(actors);
}

fn death(point: u8, group: &mut Vec<u64>, guid: u64) -> Option<u32> {
    let line = match point {
        12 => 4906,
        24 => 4908,
        28..=30 => 4911,
        _ => return None,
    };
    let index = group
        .iter()
        .position(|&member| member == guid && guid != 0)?;
    group.swap_remove(index);
    group.is_empty().then_some(line)
}

pub(super) fn summon_died(ctx: &ReducerContext, actor: u64, guid: u64) {
    let escorts = ctx.db.game_ignatz_escort();
    let Some(mut row) = escorts
        .actor()
        .find(actor)
        .filter(|r| r.life == super::current_life_seq(ctx, actor))
    else {
        return;
    };
    let Some(group) = row.summons.as_mut() else {
        return;
    };
    if let Some(line) = death(row.next, group, guid) {
        ignatz::say_to(ctx, actor, line, row.player);
    }
    escorts.scheduled_id().update(row);
}

// DialogueUpdate increments the step before reading its delay. The last line
// follows the apparent death on the next AI update (zero delay).
const OUTRO: [(u64, usize, u32); 5] = [
    (3000, 1, 4928),
    (8000, 1, 4929),
    (12000, 0, 4930),
    (15000, 1, 4932),
    (18000, 1, 4931),
];

fn outro(ctx: &ReducerContext, unit: &WorldEntity, row: &IgnatzEscort, before: u64) {
    let actors = row.summons.as_deref().unwrap_or_default();
    for (at, index, line) in OUTRO {
        if before < at && at <= row.elapsed_ms {
            if let Some(&guid) = actors.get(index).filter(|&&guid| guid != 0) {
                dialogue::say_by_guid(ctx, guid, line);
            }
            if line == 4928 {
                let _ = apply_relay_stand_state(ctx, unit.guid, 8);
            }
            if line == 4931 {
                if let Some(executioner) = actors
                    .first()
                    .and_then(|&guid| ctx.db.game_world_entity().guid().find(guid))
                {
                    let _ = super::rest::play_emote(ctx, executioner, 37, 0);
                }
            }
        }
    }
    if before < 23000 && row.elapsed_ms >= 23000 {
        crate::spell::break_channel(ctx, unit.guid);
        crate::combo::forget(ctx, unit.guid);
        crate::spell::remove_auras_on_death(ctx, unit.guid);
        if let Some(mut current) = ctx.db.game_world_entity().guid().find(unit.guid) {
            super::leg::stop(ctx, &mut current);
            current.health = 1;
            current.update(ctx);
        }
        let _ = apply_relay_unit_flags(ctx, unit.guid, NOT_SELECTABLE, RelayFlagOperation::Add);
        let _ = apply_relay_stand_state(ctx, unit.guid, 7);
    }
}

fn blocked(point: u8, remaining: usize) -> bool {
    matches!(point, 12 | 24 | 30) && remaining != 0
}

pub(super) enum Pause {
    Walking,
    Wait(u64),
    Finished,
}

// The scheduler removes the row before dispatch, so the scripted death cannot fail the quest.
pub(super) fn pause(
    ctx: &ReducerContext,
    unit: &WorldEntity,
    row: &mut IgnatzEscort,
    delta: u64,
) -> Pause {
    if unit.entry != ENTRY {
        return Pause::Walking;
    }
    let before = row.elapsed_ms;
    if row.next == 45 {
        if before >= 23000 {
            if let Some(&guid) = row
                .summons
                .as_deref()
                .and_then(|actors| actors.get(1))
                .filter(|&&guid| guid != 0)
            {
                dialogue::say_by_guid(ctx, guid, 4933);
            }
            crate::quest::group_event_happened(ctx, row.player, unit, QUEST);
            combat::force_creature_death(ctx, unit.guid);
            return Pause::Finished;
        }
        row.elapsed_ms += delta;
        outro(ctx, unit, row, before);
        return Pause::Wait(23000_u64.saturating_sub(row.elapsed_ms).max(1));
    }
    if !blocked(row.next, row.summons.as_ref().map_or(0, Vec::len)) {
        return Pause::Walking;
    }
    row.elapsed_ms += delta;
    if row.elapsed_ms > 400_000 {
        crate::quest::fail_script_group(ctx, row.player, QUEST);
        ignatz::disappear(ctx, row.actor);
        return Pause::Finished;
    }
    Pause::Wait(1000)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grark_submits_at_a_quarter_health_or_lower() {
        assert!(submits(25, 100));
        assert!(submits(1, 101));
        assert!(!submits(26, 103));
        assert!(!submits(0, 100));
    }

    #[test]
    fn grark_stops_for_four_blackrocks_at_the_twelfth_waypoint() {
        assert!(route(ENTRY, 4122).is_none());
        assert!(route(9522, QUEST).is_none());
        let (path, _) = route(ENTRY, QUEST).unwrap();
        assert_eq!(path[11], ((-7850.26, -1516.87, 138.17), 0));
        assert_eq!(path[12], (path[11].0, 3000));
        assert_eq!(
            summons(12).iter().map(|s| s.0).collect::<Vec<_>>(),
            [9522, 9522, 9605, 9605]
        );
        let mut group = vec![10, 11, 12, 13];
        for guid in [99, 10, 10, 12, 13] {
            assert_eq!(death(12, &mut group, guid), None);
            assert!(blocked(12, group.len()));
        }
        assert_eq!(death(12, &mut group, 11), Some(4906));
        assert!(!blocked(12, group.len()));
        assert_eq!(death(12, &mut group, 11), None);
    }

    #[test]
    fn grark_counts_early_drake_deaths_without_stopping_at_the_summon_point() {
        assert_eq!(
            summons(24).iter().map(|s| s.0).collect::<Vec<_>>(),
            [9522, 7042, 9522, 7042]
        );
        assert_eq!(death(24, &mut vec![4], 4), Some(4908));
        assert!(summons(28).iter().all(|s| s.0 == 7046));
        assert_eq!(summons(28).len(), 3);
        let mut group = vec![5, 6, 7];
        assert!(!blocked(28, group.len()));
        assert_eq!(death(28, &mut group, 5), None);
        assert_eq!(death(29, &mut group, 6), None);
        assert!(blocked(30, group.len()));
        assert_eq!(death(29, &mut group, 7), Some(4911));
        assert!(!blocked(30, group.len()));
        assert_eq!(PATH[30], (PATH[29].0, 3000));
    }

    #[test]
    fn grark_outro_keeps_the_executioner_and_lexlort_in_speaker_order() {
        assert_eq!(PATH[44], ((-7556.53, -1021.74, 253.21), 2000));
        let lines = OUTRO.map(|(at, slot, line)| (at, summons(45)[slot].0, line));
        assert_eq!(
            lines,
            [
                (3000, 9539, 4928),
                (8000, 9539, 4929),
                (12000, 9538, 4930),
                (15000, 9539, 4932),
                (18000, 9539, 4931)
            ]
        );
    }
}
