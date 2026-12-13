//! Rin'ji is Trapped! (hinterlands.cpp, npc_rinji).
use super::{
    eventai::{mobility::SummonDespawn, RelayFlagOperation},
    ignatz::{game_ignatz_escort, say_to, IgnatzEscort, Route},
    leg::ScriptedMove,
    presentation::apply_relay_unit_flags,
    SummonLocation,
};
use crate::{
    encounter::dungeons::dialogue, game_gameobject, game_gameobject_template, game_world_entity,
    WorldEntity,
};
use lyracore_shared::constants::unit_flags::IMMUNE_TO_NPC;
use spacetimedb::ReducerContext;

pub(super) const ENTRY: u32 = 7780;
const QUEST: u32 = 2742;
const CAGE: u32 = 142036;
const OUTRUNNER: u32 = 2691;
const AMBUSHERS: [u32; 3] = [2694, OUTRUNNER, OUTRUNNER];
const CREDIT: u8 = 17;

// script_waypoint by pointid, including the run after the roadside wait.
const PATH: Route = &[
    ((261.059, -2757.88, 122.553), 0),
    ((259.812, -2758.25, 122.555), 0),
    ((253.823, -2758.62, 122.562), 0),
    ((241.395, -2769.75, 123.309), 0),
    ((218.916, -2783.4, 123.355), 0),
    ((209.088, -2789.68, 122.001), 0),
    ((204.454, -2792.21, 120.62), 0),
    ((182.013, -2810.0, 113.887), 0),
    ((164.412, -2825.16, 107.779), 0),
    ((149.728, -2833.7, 106.224), 0),
    ((142.448, -2838.81, 109.665), 0),
    ((133.275, -2845.14, 112.606), 0),
    ((111.247, -2861.07, 116.305), 0),
    ((96.1041, -2874.89, 114.397), 0),
    ((73.3699, -2881.18, 117.666), 0),
    ((58.5792, -2889.15, 116.253), 0),
    ((33.2142, -2906.34, 115.083), 0),
    ((19.5865, -2908.71, 117.276), 7500),
    ((10.2825, -2911.61, 118.394), 0),
    ((-37.5804, -2942.73, 117.145), 0),
    ((-68.5994, -2953.69, 116.685), 0),
    ((-102.054, -2956.97, 116.677), 0),
    ((-135.994, -2955.74, 115.788), 0),
    ((-171.562, -2951.42, 115.451), 0),
];

pub(super) fn route(entry: u32, quest: u32) -> Option<(Route, u32)> {
    (entry == ENTRY && quest == QUEST).then_some((PATH, 33))
}

pub(super) fn spawn(ctx: &ReducerContext, actor: u64) {
    let _ = apply_relay_unit_flags(ctx, actor, IMMUNE_TO_NPC, RelayFlagOperation::Add);
}

pub(super) fn start(ctx: &ReducerContext, unit: &WorldEntity) {
    let cages =
        ctx.db
            .game_gameobject()
            .by_template_scope()
            .filter((CAGE, unit.map_id, unit.instance_id));
    let at = crate::world::position(ctx, unit);
    if let Some(cage) = crate::gameobject::nearest_object(cages, [at.x, at.y, at.z], 5.) {
        if let Some(template) = ctx.db.game_gameobject_template().entry().find(CAGE) {
            crate::gameobject::use_door_or_button(ctx, cage, &template);
        }
    }
    let _ = apply_relay_unit_flags(ctx, unit.guid, IMMUNE_TO_NPC, RelayFlagOperation::Remove);
}

fn active(ctx: &ReducerContext, actor: u64) -> Option<IgnatzEscort> {
    ctx.db
        .game_ignatz_escort()
        .actor()
        .find(actor)
        .filter(|row| row.life == super::current_life_seq(ctx, actor) && row.quest == QUEST)
}

pub(super) fn aggro(ctx: &ReducerContext, actor: u64, target: u64) {
    let Some(mut row) = active(ctx, actor) else {
        return;
    };
    if !row.outrunner_spoke {
        if let Some(outrunner) = ctx
            .db
            .game_world_entity()
            .guid()
            .find(target)
            .filter(|unit| unit.entry == OUTRUNNER)
        {
            row.outrunner_spoke = true;
            ctx.db.game_ignatz_escort().scheduled_id().update(row);
            dialogue::say(ctx, outrunner, 3827);
        }
    }
    if ctx.random::<u32>().is_multiple_of(4) {
        dialogue::say_by_guid(ctx, actor, if ctx.random::<bool>() { 3862 } else { 3861 });
    }
}

// Reset cancels the remaining secret, but only respawn rearms the outrunner.
pub(super) fn evade(ctx: &ReducerContext, actor: u64) {
    if let Some(mut row) = active(ctx, actor).filter(|row| row.next == CREDIT + 1) {
        row.rinji_interrupted = true;
        ctx.db.game_ignatz_escort().scheduled_id().update(row);
    }
}

fn ambush(point: u8) -> Option<(SummonLocation, ScriptedMove)> {
    let ((x, y, z), to) = match point {
        7 => (
            (191.2962, -2839.3293, 107.388),
            (166.63038, -2824.7803, 108.153),
        ),
        13 => (
            (70.972466, -2848.6748, 109.459),
            (70.88659, -2874.3354, 116.675),
        ),
        _ => return None,
    };
    Some((
        SummonLocation {
            x,
            y,
            z,
            orientation: 0.,
            lifetime_ms: 60_000,
            despawn: SummonDespawn::TimedOrCorpse,
        },
        ScriptedMove {
            to,
            run: true,
            travel_ms: 0,
            pathfinding: true,
            inform_point: Some(0),
        },
    ))
}

pub(super) fn reached(ctx: &ReducerContext, unit: &WorldEntity, player: u64, point: u8) {
    match point {
        1 => say_to(ctx, unit.guid, 3787, player),
        CREDIT => {
            say_to(ctx, unit.guid, 3790, player);
            crate::quest::group_event_happened(ctx, player, unit, QUEST);
        }
        _ => {
            let Some((spawn, movement)) = ambush(point) else {
                return;
            };
            for entry in AMBUSHERS {
                if let Err(error) = super::place_temporary_summon(ctx, unit, entry, spawn)
                    .and_then(|guid| movement.start(ctx, guid))
                {
                    spacetimedb::log::warn!("Rin'ji ambusher {entry}: {error}");
                }
            }
        }
    }
}

pub(super) fn running(entry: u32, next: u8) -> bool {
    entry == ENTRY && next > CREDIT
}

fn cues(next: u8, before: u64, elapsed: u64) -> impl Iterator<Item = u32> {
    [(3000, 3817), (6000, 3818)]
        .into_iter()
        .filter_map(move |(when, text)| {
            (next == CREDIT + 1 && before <= when && when < elapsed).then_some(text)
        })
}

pub(super) fn update(ctx: &ReducerContext, row: &IgnatzEscort, before: u64) {
    if !row.rinji_interrupted {
        for text in cues(row.next, before, row.elapsed_ms) {
            say_to(ctx, row.actor, text, row.player);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_two_ambushes_send_timed_summons_ahead_of_rinji() {
        let points: Vec<_> = (0..24).filter(|&point| ambush(point).is_some()).collect();
        assert_eq!(points, [7, 13]);
        assert_eq!(AMBUSHERS, [2694, 2691, 2691]);
        for (point, destination) in [
            (7, (166.63038, -2824.7803, 108.153)),
            (13, (70.88659, -2874.3354, 116.675)),
        ] {
            let (spawn, movement) = ambush(point).unwrap();
            assert_eq!(spawn.despawn, SummonDespawn::TimedOrCorpse);
            assert_eq!(spawn.lifetime_ms, 60_000);
            assert!(movement.run);
            assert_eq!(movement.to, destination);
        }
    }

    #[test]
    fn rinji_shares_the_secret_after_credit_then_runs_home() {
        assert!(route(7781, 2742).is_none());
        assert!(route(7780, 2743).is_none());
        let (path, faction) = route(7780, 2742).unwrap();
        assert_eq!(faction, 33);
        assert_eq!(path.len(), 24);
        assert_eq!(path[17], ((19.5865, -2908.71, 117.276), 7500));
        assert!(!running(ENTRY, 17));
        assert!(running(ENTRY, 18));
        assert_eq!(cues(18, 0, 3000).next(), None);
        assert_eq!(cues(18, 3000, 4000).collect::<Vec<_>>(), [3817]);
        assert_eq!(cues(18, 4000, 7500).collect::<Vec<_>>(), [3818]);
        assert_eq!(cues(19, 0, 7500).next(), None);
    }
}
