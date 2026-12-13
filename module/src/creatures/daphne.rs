//! The Tome of Valor (vMaNGOS westfall.cpp, npc_daphne_stilwell).
use super::{
    eventai::{mobility::SummonDespawn, relay::RelayEquipment},
    ignatz::{game_ignatz_escort, Route},
    presentation, SummonLocation,
};
use crate::{
    combat::reach::{in_melee_reach, MeleeBody},
    encounter::dungeons::dialogue::say_by_guid,
    game_world_entity,
    spell::{self, CastRequest, CreatureSpellCasterAdmission},
    WorldEntity,
};
use lyracore_shared::constants::sheath_state;
use spacetimedb::ReducerContext;

pub(super) const ENTRY: u32 = 6182;
const QUEST: u32 = 1651;
const RAIDER: u32 = 6180;

// script_waypoint 6182. Each stop outside the house has its own wave and wait.
const PATH: Route = &[
    ((-11480.7, 1545.09, 49.8986), 0),
    ((-11466.8, 1530.15, 50.2636), 0),
    ((-11465.2, 1528.34, 50.9544), 0),
    ((-11463.0, 1525.24, 50.9377), 0),
    ((-11461.0, 1526.61, 50.9377), 5000),
    ((-11463.0, 1525.24, 50.9377), 0),
    ((-11465.2, 1528.34, 50.9544), 0),
    ((-11468.4, 1535.08, 50.4009), 15000),
    ((-11468.4, 1535.08, 50.4009), 15000),
    ((-11468.4, 1535.08, 50.4009), 10000),
    ((-11467.9, 1532.46, 50.3489), 0),
    ((-11466.1, 1529.86, 50.2094), 0),
    ((-11463.0, 1525.24, 50.9377), 0),
    ((-11461.0, 1526.61, 50.9377), 5000),
    ((-11463.0, 1525.24, 50.9377), 0),
    ((-11465.2, 1528.34, 50.9544), 0),
    ((-11470.3, 1537.28, 50.3785), 0),
    ((-11475.6, 1548.68, 50.1844), 0),
    ((-11482.3, 1557.41, 48.6245), 0),
];

pub(super) fn route(entry: u32, quest: u32) -> Option<(Route, u32)> {
    ((entry, quest) == (ENTRY, QUEST)).then_some((PATH, 0))
}

pub(super) fn start(ctx: &ReducerContext, actor: u64) {
    say_by_guid(ctx, actor, 2360);
}

pub(super) fn running(entry: u32, next: u8) -> bool {
    entry == ENTRY && next <= 10
}

fn raiders(count: usize) -> impl Iterator<Item = SummonLocation> {
    [
        (-11450.836, 1569.755, 54.267, 4.230),
        (-11449.697, 1569.124, 54.421, 4.206),
        (-11448.237, 1568.307, 54.620, 4.206),
        (-11448.037, 1570.213, 54.961, 4.283),
        (-11449.018, 1570.738, 54.828, 4.220),
    ]
    .into_iter()
    .take(count)
    .map(|(x, y, z, orientation)| SummonLocation {
        x,
        y,
        z,
        orientation,
        lifetime_ms: 30_000,
        despawn: SummonDespawn::TimedOutOfCombat,
    })
}

#[derive(Debug, PartialEq)]
enum Cue {
    PickUp,
    Wave(usize),
    Say(u32),
    PutAway,
    Credit,
}

fn arrival(point: u8) -> Option<Cue> {
    match point {
        4 => Some(Cue::PickUp),
        7 => Some(Cue::Wave(3)),
        8 => Some(Cue::Wave(4)),
        9 => Some(Cue::Wave(5)),
        11 => Some(Cue::Say(3090)),
        13 => Some(Cue::PutAway),
        17 => Some(Cue::Credit),
        _ => None,
    }
}

fn change_equipment(ctx: &ReducerContext, unit: &WorldEntity, pickup: bool) {
    let change = RelayEquipment {
        reset_default: !pickup,
        main_hand: 6946,
        off_hand: -1,
        ranged: -1,
    };
    if let Err(error) = presentation::apply_equipment(ctx, unit, change) {
        spacetimedb::log::warn!("Daphne's equipment: {error}");
    }
    if let Some(mut current) = ctx.db.game_world_entity().guid().find(unit.guid) {
        let state = if pickup {
            sheath_state::RANGED
        } else {
            sheath_state::UNARMED
        };
        current.unit_bytes_2 = sheath_state::packed_with(current.unit_bytes_2, state);
        current.emote_state = 133;
        current.update(ctx);
    }
}

pub(super) fn reached(ctx: &ReducerContext, unit: &WorldEntity, player: u64, point: u8) {
    match arrival(point) {
        Some(Cue::PickUp) => change_equipment(ctx, unit, true),
        Some(Cue::PutAway) => change_equipment(ctx, unit, false),
        Some(Cue::Wave(count)) => {
            if point != 7 {
                if let Some(current) = ctx.db.game_world_entity().guid().find(unit.guid) {
                    let _ = crate::world::apply_set_sheathed(ctx, current, sheath_state::RANGED);
                }
            }
            for location in raiders(count) {
                match super::place_temporary_summon(ctx, unit, RAIDER, location) {
                    Ok(guid) => {
                        crate::combat::arm_creature_engagement(ctx, guid, unit.guid, false);
                    }
                    Err(error) => spacetimedb::log::warn!("Daphne's raider: {error}"),
                }
            }
        }
        Some(Cue::Say(text)) => say_by_guid(ctx, unit.guid, text),
        Some(Cue::Credit) => {
            crate::quest::group_event_happened(ctx, player, unit, QUEST);
        }
        None => {}
    }
}

// Reset uses the last point reached. The scheduler already advanced its cursor.
fn reset_line(next: u8) -> Option<u32> {
    match next {
        8 => Some(5269),
        9 => Some(2369),
        10 => Some(2358),
        _ => None,
    }
}

pub(super) fn evade(ctx: &ReducerContext, actor: u64) {
    if let Some(text) = ctx
        .db
        .game_ignatz_escort()
        .actor()
        .find(actor)
        .filter(|row| row.quest == QUEST && row.life == super::current_life_seq(ctx, actor))
        .and_then(|row| reset_line(row.next))
    {
        say_by_guid(ctx, actor, text);
    }
}

// The escort scheduler wakes once per second while fighting.
pub(super) fn shoot(ctx: &ReducerContext, unit: &WorldEntity) {
    let Some(target) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(unit.target_guid)
        .filter(|target| {
            !target.dead && crate::helpers::in_same_partition(target, unit.map_id, unit.instance_id)
        })
    else {
        return;
    };
    if !in_melee_reach(&MeleeBody::of(ctx, unit), &MeleeBody::of(ctx, &target)) {
        let request = CastRequest::new(unit.guid, 6660, unit.level as u8, target.guid);
        let _ = spell::begin_cast(ctx, &request, CreatureSpellCasterAdmission::Living);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn daphne_walks_after_ten_and_credits_before_the_last_stop() {
        assert!(route(6180, 1651).is_none());
        assert!(route(6182, 1652).is_none());
        let (path, faction) = route(6182, 1651).unwrap();
        assert_eq!(faction, 0);
        assert_eq!(path.len(), 19);
        assert!(running(6182, 10));
        assert!(!running(6182, 11));
        assert!(!running(6180, 10));
        assert_eq!(path[4], path[13]);
        assert_eq!(path[7].0, path[8].0);
        assert_eq!(path[8].0, path[9].0);
        assert_eq!(path[17].0, (-11475.6, 1548.68, 50.1844));
        let cues: Vec<_> = path
            .iter()
            .enumerate()
            .filter_map(|(i, &(_, wait))| arrival(i as u8).map(|cue| (i, cue, wait)))
            .collect();
        assert_eq!(
            cues,
            [
                (4, Cue::PickUp, 5000),
                (7, Cue::Wave(3), 15000),
                (8, Cue::Wave(4), 15000),
                (9, Cue::Wave(5), 10000),
                (11, Cue::Say(3090), 0),
                (13, Cue::PutAway, 5000),
                (17, Cue::Credit, 0),
            ]
        );
    }

    #[test]
    fn daphne_adds_one_raider_per_wave_and_speaks_on_reset() {
        let all: Vec<_> = raiders(5).collect();
        assert_eq!(all.len(), 5);
        assert_eq!(all[0].x, -11450.836);
        assert_eq!(all[4].y, 1570.738);
        for at in &all {
            assert_eq!(at.lifetime_ms, 30000);
            assert_eq!(at.despawn, SummonDespawn::TimedOutOfCombat);
        }
        assert_eq!(reset_line(7), None);
        for (point, count, text) in [(7, 3, 5269), (8, 4, 2369), (9, 5, 2358)] {
            let Some(Cue::Wave(size)) = arrival(point) else {
                panic!("missing wave")
            };
            assert_eq!(raiders(size).collect::<Vec<_>>(), all[..count]);
            assert_eq!(reset_line(point + 1), Some(text));
        }
        assert_eq!(reset_line(11), None);
    }
}
