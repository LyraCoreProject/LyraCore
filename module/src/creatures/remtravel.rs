//! The Absent Minded Prospector (darkshore.cpp, npc_prospector_remtravel).
use super::{
    eventai::{mobility::SummonDespawn, RelayFlagOperation},
    ignatz::{say_to, Route},
    presentation::apply_relay_unit_flags,
    SummonLocation,
};
use crate::{game_world_entity, WorldEntity};
use lyracore_shared::constants::unit_flags::IMMUNE_TO_NPC;
use spacetimedb::ReducerContext;

pub(super) const ENTRY: u32 = 2917;
const QUEST: u32 = 731;
const ALLIANCE_NEUTRAL_PASSIVE: u32 = 10;
const QUESTION: u32 = 6;
const TALK: u32 = 1;

// script_waypoint by pointid. Coincident points have separate waits and cues.
const PATH: Route = &[
    ((4675.81, 598.615, 17.6457), 0),
    ((4672.84, 599.325, 16.4176), 0),
    ((4663.45, 607.43, 10.4948), 0),
    ((4655.97, 613.761, 8.52327), 0),
    ((4640.8, 623.999, 8.37705), 0),
    ((4631.68, 630.801, 6.415), 5000),
    ((4633.53, 632.476, 6.50983), 0),
    ((4639.41, 637.121, 13.3381), 0),
    ((4641.19, 638.577, 13.4229), 5000),
    ((4641.19, 638.577, 13.4229), 3000),
    ((4639.63, 637.234, 13.3398), 0),
    ((4631.68, 630.801, 6.415), 0),
    ((4624.71, 631.724, 6.26403), 0),
    ((4623.53, 629.719, 6.20134), 5000),
    ((4632.03, 641.491, 7.404), 0),
    ((4628.08, 646.288, 7.551), 0),
    ((4623.37, 649.335, 7.229), 0),
    ((4625.96, 643.41, 6.641), 0),
    ((4622.62, 637.222, 6.31285), 0),
    ((4619.76, 637.386, 6.31205), 5000),
    ((4620.03, 637.368, 6.31205), 0),
    ((4624.15, 637.56, 6.3139), 0),
    ((4622.97, 634.016, 6.29498), 0),
    ((4616.93, 630.303, 6.23919), 0),
    ((4614.55, 616.983, 5.68764), 0),
    ((4610.28, 610.029, 5.44254), 0),
    ((4601.15, 604.112, 2.05486), 0),
    ((4573.92, 582.566, 0.749801), 0),
    ((4566.72, 564.078, 1.34308), 0),
    ((4599.08, 572.583, 1.20188), 0),
    ((4606.51, 565.907, 1.26966), 5000),
    ((4606.51, 565.907, 1.26966), 1000),
    ((4599.08, 572.583, 1.20188), 0),
    ((4566.72, 564.078, 1.34308), 0),
    ((4553.62, 572.625, 1.25964), 0),
    ((4550.97, 567.231, 1.34551), 0),
    ((4549.4, 567.61, 1.33093), 5000),
    ((4549.65, 567.126, 1.34735), 0),
    ((4553.62, 572.625, 1.25964), 0),
    ((4573.92, 582.566, 0.749801), 0),
    ((4594.21, 598.533, 1.03406), 0),
    ((4601.19, 604.283, 2.06015), 0),
    ((4609.54, 610.845, 5.40222), 0),
    ((4624.8, 618.076, 5.85154), 0),
    ((4632.41, 623.778, 7.28624), 0),
    ((4645.92, 621.984, 8.57997), 0),
    ((4658.67, 611.093, 8.89175), 0),
    ((4671.92, 599.752, 16.0124), 5000),
    ((4676.98, 600.65, 17.8257), 5000),
];

pub(super) fn route(entry: u32, quest: u32) -> Option<(Route, u32)> {
    ((entry, quest) == (ENTRY, QUEST)).then_some((PATH, ALLIANCE_NEUTRAL_PASSIVE))
}

pub(super) fn spawn(ctx: &ReducerContext, actor: u64) {
    let _ = apply_relay_unit_flags(ctx, actor, IMMUNE_TO_NPC, RelayFlagOperation::Add);
}

fn emote(ctx: &ReducerContext, actor: u64, id: u32) {
    if let Some(unit) = ctx.db.game_world_entity().guid().find(actor) {
        let _ = super::rest::play_emote(ctx, unit, id, 0);
    }
}

pub(super) fn start(ctx: &ReducerContext, actor: u64, player: u64) {
    say_to(ctx, actor, 925, player);
    emote(ctx, actor, QUESTION);
    let _ = apply_relay_unit_flags(ctx, actor, IMMUNE_TO_NPC, RelayFlagOperation::Remove);
}

pub(super) fn aggro(ctx: &ReducerContext, actor: u64, target: u64) {
    if ctx.random::<u32>().is_multiple_of(2) {
        say_to(ctx, actor, 941, target);
    }
}

#[derive(Debug, PartialEq)]
enum Cue {
    Say(u32),
    Emote(u32),
    Ambush,
    Credit,
}

fn arrival(point: u8) -> &'static [Cue] {
    use Cue::*;
    match point {
        5 => &[Say(926)],
        9 => &[Say(927), Emote(QUESTION)],
        10 | 20 | 37 => &[Ambush],
        13 => &[Say(928), Emote(QUESTION)],
        18 => &[Say(929)],
        19 => &[Say(930), Emote(QUESTION)],
        30 => &[Say(931), Say(932)],
        31 => &[Say(933)],
        36 => &[Say(935), Emote(QUESTION)],
        47 => &[Say(936), Emote(TALK)],
        48 => &[Say(937), Credit],
        _ => &[],
    }
}

fn ambush(point: u8, (x, y, z): (f32, f32, f32)) -> impl Iterator<Item = (u32, SummonLocation)> {
    let scout = 2158;
    let wave = match point {
        10 => [Some((scout, 4639.86, 631.96, 7.48, 4.7)), None],
        // DoSpawnCreature adds world-axis offsets to the current position.
        20 => [
            Some((scout, x - 10., y + 5., z, 0.)),
            Some((scout, x - 10., y + 7., z, 0.)),
        ],
        37 => [
            Some((2159, 4564.11, 553.67, 5.21, 2.26)),
            Some((2160, 4569.33, 549.43, 5.61, 2.4)),
        ],
        _ => [None, None],
    };
    wave.into_iter()
        .flatten()
        .map(|(entry, x, y, z, orientation)| {
            (
                entry,
                SummonLocation {
                    x,
                    y,
                    z,
                    orientation,
                    lifetime_ms: 30_000,
                    despawn: SummonDespawn::TimedOutOfCombat,
                },
            )
        })
}

pub(super) fn reached(ctx: &ReducerContext, unit: &WorldEntity, player: u64, point: u8) {
    for cue in arrival(point) {
        match *cue {
            Cue::Say(text) => say_to(ctx, unit.guid, text, player),
            Cue::Emote(id) => emote(ctx, unit.guid, id),
            Cue::Ambush => {
                let at = crate::world::position(ctx, unit);
                for (entry, location) in ambush(point, (at.x, at.y, at.z)) {
                    match super::place_temporary_summon(ctx, unit, entry, location) {
                        Ok(guid) => {
                            crate::combat::arm_creature_engagement(ctx, guid, player, false);
                        }
                        Err(error) => {
                            spacetimedb::log::warn!("Remtravel ambusher {entry}: {error}")
                        }
                    }
                }
            }
            Cue::Credit => crate::quest::group_event_happened(ctx, player, unit, QUEST),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Cue::*;

    #[test]
    fn remtravel_inspects_the_stone_then_credits_at_48_before_the_final_wait() {
        assert!(route(2917, 729).is_none());
        assert!(route(2913, 731).is_none());
        let (path, faction) = route(2917, 731).unwrap();
        assert_eq!(faction, 10);
        assert_eq!(path.len(), 49);
        assert_eq!(path[8].0, path[9].0);
        assert_eq!(path[30].0, path[31].0);
        let stops: Vec<_> = path
            .iter()
            .enumerate()
            .filter_map(|(i, &(_, wait))| {
                let cues = arrival(i as u8);
                (wait != 0 || !cues.is_empty()).then_some((i, wait, cues))
            })
            .collect();
        let expected: &[(usize, u32, &[Cue])] = &[
            (5, 5000, &[Say(926)]),
            (8, 5000, &[]),
            (9, 3000, &[Say(927), Emote(6)]),
            (10, 0, &[Ambush]),
            (13, 5000, &[Say(928), Emote(6)]),
            (18, 0, &[Say(929)]),
            (19, 5000, &[Say(930), Emote(6)]),
            (20, 0, &[Ambush]),
            (30, 5000, &[Say(931), Say(932)]),
            (31, 1000, &[Say(933)]),
            (36, 5000, &[Say(935), Emote(6)]),
            (37, 0, &[Ambush]),
            (47, 5000, &[Say(936), Emote(1)]),
            (48, 5000, &[Say(937), Credit]),
        ];
        assert_eq!(stops, expected);
    }

    #[test]
    fn remtravel_offsets_only_the_tent_scouts_and_despawns_out_of_combat() {
        let waves: Vec<_> = (0..49)
            .flat_map(|point| {
                ambush(point, (100., 200., 3.)).map(move |(entry, at)| {
                    assert_eq!(at.lifetime_ms, 30_000);
                    assert_eq!(at.despawn, SummonDespawn::TimedOutOfCombat);
                    (point, entry, at.x, at.y, at.z, at.orientation)
                })
            })
            .collect();
        assert_eq!(
            waves,
            [
                (10, 2158, 4639.86, 631.96, 7.48, 4.7),
                (20, 2158, 90., 205., 3., 0.),
                (20, 2158, 90., 207., 3., 0.),
                (37, 2159, 4564.11, 553.67, 5.21, 2.26),
                (37, 2160, 4569.33, 549.43, 5.61, 2.4),
            ]
        );
    }
}
