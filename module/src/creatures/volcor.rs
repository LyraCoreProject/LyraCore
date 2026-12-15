//! Escape Through Force and Escape Through Stealth (darkshore.cpp, npc_volcor).
use super::{
    eventai::{mobility::SummonDespawn, scourge, RelayFlagOperation},
    grark::Pause,
    ignatz::{self, IgnatzEscort, Route},
    leg::{self, ScriptedMove},
    presentation::{apply_relay_npc_flags, apply_relay_stand_state, apply_relay_unit_flags},
    rest, SummonLocation,
};
use crate::{encounter::dungeons::dialogue, game_world_entity, spell, world, WorldEntity};
use lyracore_shared::constants::{npc_flags, unit_flags::IMMUNE_TO_NPC};
use spacetimedb::ReducerContext;

pub(super) const ENTRY: u32 = 3692;
const FORCE: u32 = 994;
const STEALTH: u32 = 995;
const GRIMCLAW: u32 = 3695;
const MOONSTALKER_FORM: u32 = 10849;
const REUNION_MS: u32 = 16_000;

// script_waypoint starts at 1. The scripted pause at 15 supersedes its 10s wait.
const ROAD: Route = &[
    ((4608.43, -6.32, 69.74), 1000),
    ((4608.43, -6.32, 69.74), 4000),
    ((4604.54, -5.17, 69.51), 0),
    ((4604.26, -2.02, 69.42), 0),
    ((4607.75, 3.79, 70.13), 1000),
    ((4607.75, 3.79, 70.13), 0),
    ((4619.77, 27.47, 70.40), 0),
    ((4626.28, 42.46, 68.75), 0),
    ((4633.13, 51.17, 67.4), 0),
    ((4639.67, 79.03, 61.74), 0),
    ((4647.54, 94.25, 59.92), 0),
    ((4682.08, 113.47, 54.83), 0),
    ((4705.28, 137.81, 53.36), 0),
    ((4730.3, 158.76, 52.33), 0),
    ((4756.47, 195.65, 53.61), REUNION_MS),
];

// aVolcorLocations uses point motion with no waits, including the repeated point.
const ESCAPE: Route = &[
    ROAD[2],
    ROAD[3],
    ROAD[5],
    ROAD[5],
    ROAD[6],
    ((4640.33, 33.74, 68.22), 0),
];

pub(super) fn route(entry: u32, quest: u32) -> Option<(Route, u32)> {
    match (entry, quest) {
        (ENTRY, FORCE) => Some((ROAD, 0)),
        (ENTRY, STEALTH) => Some((ESCAPE, 35)),
        _ => None,
    }
}

pub(super) fn running(entry: u32, quest: u32) -> bool {
    (entry, quest) == (ENTRY, STEALTH)
}

pub(super) fn spawn(ctx: &ReducerContext, actor: u64) {
    let _ = apply_relay_unit_flags(ctx, actor, IMMUNE_TO_NPC, RelayFlagOperation::Add);
    let _ = apply_relay_npc_flags(
        ctx,
        actor,
        npc_flags::GOSSIP | npc_flags::QUESTGIVER,
        RelayFlagOperation::Add,
    );
}

fn face(ctx: &ReducerContext, guid: u64, target: &WorldEntity) {
    if let Some(mut mover) = ctx.db.game_world_entity().guid().find(guid) {
        let at = world::position(ctx, target);
        leg::stop_facing(ctx, &mut mover, (at.x, at.y));
        mover.update(ctx);
    }
}

pub(super) fn start(ctx: &ReducerContext, actor: u64, player: u64, quest: u32) {
    let _ = apply_relay_stand_state(ctx, actor, 0);
    if let Some(target) = ctx.db.game_world_entity().guid().find(player) {
        face(ctx, actor, &target);
    }
    if quest == FORCE {
        let _ = apply_relay_unit_flags(ctx, actor, IMMUNE_TO_NPC, RelayFlagOperation::Remove);
    }
}

pub(super) fn aggro(ctx: &ReducerContext, actor: u64) {
    let roll = ctx.random::<u32>() % 5;
    if roll < 3 {
        dialogue::say_by_guid(ctx, actor, 1251 + roll);
    }
}

type Ambusher = (u32, f32, f32, f32, f32);
const BLACKWOOD: [Ambusher; 6] = [
    (2171, 4630.2, 22.6, 70.1, 2.4),
    (2170, 4603.8, 53.5, 70.4, 5.4),
    (2171, 4627.5, 100.4, 62.7, 5.8),
    (2170, 4692.8, 75.8, 56.7, 3.1),
    (2170, 4747.8, 152.8, 54.6, 2.4),
    (2170, 4711.7, 109.1, 53.5, 2.4),
];

fn wave(waypoint: u8) -> &'static [Ambusher] {
    match waypoint {
        5 => &BLACKWOOD[..2],
        11 => &BLACKWOOD[2..], // WaypointReached falls through into case 13.
        13 => &BLACKWOOD[4..],
        _ => &[],
    }
}

fn grants_credit(quest: u32, point: u8) -> bool {
    matches!((quest, point), (FORCE, 14) | (STEALTH, 5))
}

pub(super) fn reached(
    ctx: &ReducerContext,
    unit: &WorldEntity,
    player: u64,
    quest: u32,
    point: u8,
) {
    if grants_credit(quest, point) {
        crate::quest::group_event_happened(ctx, player, unit, quest);
    }
    if quest != FORCE {
        return;
    }
    let waypoint = point + 1;
    match waypoint {
        2 => dialogue::say_by_guid(ctx, unit.guid, 1237),
        6 => dialogue::say_by_guid(ctx, unit.guid, 1250),
        _ => {}
    }
    for &(entry, x, y, z, orientation) in wave(waypoint) {
        let at = SummonLocation {
            x,
            y,
            z,
            orientation,
            lifetime_ms: 20_000,
            despawn: SummonDespawn::TimedOutOfCombat,
        };
        match super::place_temporary_summon(ctx, unit, entry, at) {
            Ok(guid) => {
                crate::combat::arm_creature_engagement(ctx, guid, unit.guid, false);
            }
            Err(error) => spacetimedb::log::warn!("Volcor's ambusher {entry}: {error}"),
        }
    }
}

fn grimclaw(ctx: &ReducerContext, unit: &WorldEntity) -> Option<u64> {
    scourge::nearby(ctx, unit, GRIMCLAW, 40).first().copied()
}

fn reunion(ctx: &ReducerContext, unit: &WorldEntity, before: u64, elapsed: u64) -> Option<()> {
    let due = |ms| before < ms && ms <= elapsed;
    if due(3000) {
        dialogue::say_by_guid(ctx, unit.guid, 1243);
    }
    if due(4000) {
        face(ctx, grimclaw(ctx, unit)?, unit);
    }
    if due(7000) {
        let bear = grimclaw(ctx, unit)?;
        let at = world::position(ctx, unit);
        let movement = ScriptedMove {
            to: (at.x + 3., at.y + 2., at.z),
            run: true,
            travel_ms: 0,
            pathfinding: true,
            inform_point: None,
        };
        if let Err(error) = movement.start(ctx, bear) {
            spacetimedb::log::warn!("Grimclaw approaching Volcor: {error}");
        }
        dialogue::say_by_guid(ctx, bear, 1241);
    }
    if due(11_000) {
        dialogue::say_by_guid(ctx, unit.guid, 1244);
    }
    if elapsed >= u64::from(REUNION_MS) {
        if let Some(bear) = grimclaw(ctx, unit) {
            ignatz::disappear(ctx, bear);
        }
        return None;
    }
    Some(())
}

pub(super) fn pause(
    ctx: &ReducerContext,
    unit: &WorldEntity,
    row: &mut IgnatzEscort,
    delta: u64,
) -> Pause {
    let before = row.elapsed_ms;
    let elapsed = before + delta;
    if row.quest == FORCE && usize::from(row.next) == ROAD.len() {
        if reunion(ctx, unit, before, elapsed).is_none() {
            ignatz::disappear(ctx, row.actor);
            return Pause::Finished;
        }
        row.elapsed_ms = elapsed;
        return Pause::Wait(u64::from(REUNION_MS) - elapsed);
    }
    if row.quest == STEALTH {
        if !crate::quest::quest_is_incomplete(ctx, row.player, STEALTH) {
            ignatz::disappear(ctx, row.actor);
            return Pause::Finished;
        }
        if row.next == 0 {
            // StealthDialogueStep 0 runs on the first AI update after acceptance.
            if before == 0 && elapsed != 0 {
                let _ = rest::play_emote(ctx, unit.clone(), 2, 0); // EMOTE_ONESHOT_BOW
            }
            if before < 1000 && elapsed >= 1000 {
                ignatz::say_to(ctx, row.actor, 1236, row.player);
            }
            if before < 5000 && elapsed >= 5000 {
                let cast = spell::CreatureSpellStart {
                    caster_guid: unit.guid,
                    caster_level: unit.level as u8,
                    spell_id: MOONSTALKER_FORM,
                    mode: spell::CreatureSpellStartMode::Direct,
                    target: spell::CreatureSpellTarget::Unit(unit.guid),
                    interrupt_previous: false,
                    admission: spell::CreatureSpellCasterAdmission::Living,
                };
                if let Err(error) = spell::start_creature_spell(ctx, cast) {
                    spacetimedb::log::warn!("Volcor's Moonstalker Form: {error}");
                }
            }
            if elapsed < 9000 {
                row.elapsed_ms = elapsed;
                let next = if elapsed < 1000 {
                    1000
                } else if elapsed < 5000 {
                    5000
                } else {
                    9000
                };
                return Pause::Wait(next - elapsed);
            }
        }
    }
    // Walking lets advance account for this tick's delta.
    Pause::Walking
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn force_walks_fifteen_waypoints_and_credits_before_the_reunion() {
        assert!(route(3693, 994).is_none());
        assert!(route(3692, 993).is_none());
        let (path, faction) = route(3692, 994).unwrap();
        assert_eq!(faction, 0);
        assert!(!running(3692, 994));
        assert_eq!(path.len(), 15);
        assert_eq!(path[14], ((4756.47, 195.65, 53.61), 16_000));
        for point in 0..15 {
            assert_eq!(grants_credit(994, point), point == 14);
        }
        let waves: Vec<_> = (1..=15)
            .filter(|&i| !wave(i).is_empty())
            .map(|i| (i, wave(i).iter().map(|a| a.0).collect::<Vec<_>>()))
            .collect();
        assert_eq!(
            waves,
            [
                (5, vec![2171, 2170]),
                (11, vec![2171, 2170, 2170, 2170]),
                (13, vec![2170, 2170])
            ]
        );
        assert_eq!(&wave(11)[2..], wave(13));
    }

    #[test]
    fn stealth_runs_six_points_without_waits_and_credits_at_five() {
        assert!(route(3695, 995).is_none());
        assert!(running(3692, 995));
        let (path, faction) = route(3692, 995).unwrap();
        assert_eq!(faction, 35);
        assert_eq!(path.len(), 6);
        assert!(path.iter().all(|p| p.1 == 0));
        assert_eq!(path[0].0, (4604.54, -5.17, 69.51));
        assert_eq!(path[2], path[3]);
        assert_eq!(path[5].0, (4640.33, 33.74, 68.22));
        for point in 0..15 {
            assert_eq!(grants_credit(995, point), point == 5);
        }
    }
}
