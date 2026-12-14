//! Death From Below is a paused escort. The event clock keeps running during combat.
use super::{
    eventai::{
        mobility::{game_creature_ai_summon_origin, SummonDespawn},
        RelayFlagOperation,
    },
    grark::Pause,
    ignatz::{self, game_ignatz_escort, IgnatzEscort},
    leg::ScriptedMove,
    presentation::apply_relay_npc_flags,
    SummonLocation,
};
use crate::{combat, encounter::dungeons::dialogue, game_world_entity, quest, world, WorldEntity};
use lyracore_shared::constants::npc_flags;
use spacetimedb::ReducerContext;

pub(super) const ENTRY: u32 = 2610;
pub(super) const QUEST: u32 = 667;
const RAIDER: u32 = 2595;
const SORCERESS: u32 = 2596;
const SPAWNS: [(f32, f32, f32); 3] = [
    (-2154.049, -1969.738, 15.371),
    (-2157.606, -1972.530, 15.552),
    (-2157.533, -1968.904, 15.410),
];

pub(super) fn start(ctx: &ReducerContext, mut unit: WorldEntity) {
    super::leg::face(ctx, &mut unit, 2.67);
    let guid = unit.guid;
    unit.update(ctx);
    dialogue::say_by_guid(ctx, guid, 6372);
}

fn defender(ctx: &ReducerContext, unit: &WorldEntity) -> Option<WorldEntity> {
    if !matches!(unit.entry, RAIDER | SORCERESS) {
        return None;
    }
    let origin = ctx
        .db
        .game_creature_ai_summon_origin()
        .creature_guid()
        .find(unit.guid)?;
    ctx.db
        .game_world_entity()
        .guid()
        .find(origin.summoner_guid)
        .filter(|owner| {
            owner.entry == ENTRY
                && crate::helpers::in_same_partition(owner, unit.map_id, unit.instance_id)
        })
}

pub(crate) fn unrewarded(ctx: &ReducerContext, unit: &WorldEntity) -> bool {
    defender(ctx, unit).is_some()
}

pub(super) fn arrived(ctx: &ReducerContext, unit: &WorldEntity, point: u32) {
    if point != 0 || unit.dead {
        return;
    }
    let Some(owner) = defender(ctx, unit).filter(|u| !u.dead) else {
        return;
    };
    for (actor, target) in [(unit, &owner), (&owner, unit)] {
        crate::threat::add_threat(ctx, actor.guid, target.guid, 10);
        if !actor.in_combat() {
            combat::arm_creature_engagement(ctx, actor.guid, target.guid, false);
        }
    }
}

fn wave(number: u8) -> &'static [u32] {
    match number {
        1 | 3 => &[RAIDER, RAIDER, SORCERESS],
        2 => &[RAIDER, RAIDER],
        _ => &[],
    }
}

fn summon(ctx: &ReducerContext, unit: &WorldEntity, row: &mut IgnatzEscort) {
    if row.next == 3 {
        dialogue::say_by_guid(ctx, unit.guid, 863);
    }
    let group = row.summons.get_or_insert_with(Vec::new);
    for (&entry, (x, y, z)) in wave(row.next).iter().zip(SPAWNS) {
        let at = SummonLocation {
            x,
            y,
            z,
            orientation: 5.54,
            lifetime_ms: 60_000,
            despawn: SummonDespawn::TimedOrDead,
        };
        let guid = match super::place_temporary_summon(ctx, unit, entry, at) {
            Ok(guid) => guid,
            Err(error) => {
                spacetimedb::log::warn!("Daggerspine wave: {error}");
                continue;
            }
        };
        if row.next == 1 && entry == RAIDER && group.is_empty() {
            dialogue::say_by_guid(ctx, guid, 854);
        }
        group.push(guid);
        let movement = ScriptedMove {
            to: (-2109.839, -2017.029, 6.008),
            run: true,
            travel_ms: 0,
            pathfinding: true,
            inform_point: Some(0),
        };
        if let Err(error) = movement.start(ctx, guid) {
            spacetimedb::log::warn!("Daggerspine approach: {error}");
        }
    }
}

// A timeout is not a kill. Only SummonedCreatureJustDied reduces the outstanding count.
pub(super) fn died(ctx: &ReducerContext, actor: u64, summon: u64) {
    let escorts = ctx.db.game_ignatz_escort();
    let Some(mut row) = escorts
        .actor()
        .find(actor)
        .filter(|r| r.quest == QUEST && r.life == super::current_life_seq(ctx, actor))
    else {
        return;
    };
    if let Some(group) = &mut row.summons {
        group.retain(|&guid| guid != summon);
        escorts.scheduled_id().update(row);
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Step {
    Wait,
    Wave,
    Credit,
}

fn step(waves: u8, elapsed: u64, alive: bool) -> Step {
    if elapsed <= 20_000 {
        Step::Wait
    } else if waves < 3 {
        Step::Wave
    } else if alive {
        Step::Wait
    } else {
        Step::Credit
    }
}

pub(super) fn update(
    ctx: &ReducerContext,
    unit: &WorldEntity,
    row: &mut IgnatzEscort,
    delta: u64,
) -> Pause {
    use combat::reach::bounding_radius;
    if row.range_check_ms < delta {
        row.range_check_ms = 3000;
        let present = ctx
            .db
            .game_world_entity()
            .guid()
            .find(row.player)
            .is_some_and(|player| {
                crate::helpers::in_same_partition(&player, unit.map_id, unit.instance_id)
                    && world::distance_sq(ctx, unit, &player)
                        < (150.0 + bounding_radius(ctx, unit) + bounding_radius(ctx, &player))
                            .powi(2)
            });
        if !present {
            ignatz::disappear(ctx, unit.guid);
            return Pause::Finished;
        }
    } else {
        row.range_check_ms -= delta;
    }
    row.elapsed_ms += delta;
    let alive = row.summons.as_ref().is_some_and(|group| !group.is_empty());
    match step(row.next, row.elapsed_ms, alive) {
        Step::Wait => {}
        Step::Wave => {
            row.next += 1;
            row.elapsed_ms = 0;
            summon(ctx, unit, row);
        }
        Step::Credit => {
            quest::group_event_happened(ctx, row.player, unit, QUEST);
            let _ = apply_relay_npc_flags(
                ctx,
                unit.guid,
                npc_flags::QUESTGIVER,
                RelayFlagOperation::Add,
            );
            return Pause::Finished;
        }
    }
    let wait = if row.elapsed_ms > 20_000 {
        1000
    } else {
        20_001 - row.elapsed_ms
    };
    Pause::Wait(wait.min(row.range_check_ms + 1))
}

#[test]
fn death_from_below_waits_for_three_waves_and_the_last_survivor() {
    assert_eq!(step(0, 20_000, false), Step::Wait);
    for waves in 0..3 {
        assert_eq!(step(waves, 20_001, true), Step::Wave);
    }
    assert_eq!(wave(1), &[2595, 2595, 2596]);
    assert_eq!(wave(2), &[2595, 2595]);
    assert_eq!(wave(3), wave(1));
    assert_eq!(step(3, 20_000, false), Step::Wait);
    assert_eq!(step(3, 20_001, true), Step::Wait);
    assert_eq!(step(3, 20_001, false), Step::Credit);
}
