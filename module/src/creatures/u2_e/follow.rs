//! Feralas and Tanaris, npc_shay_leafrunnerAI and npc_toogaAI.
use super::*;
use crate::{
    creatures::{
        eventai::{movement, FollowInstruction, RelayFlagOperation},
        ignatz::{disappear, say_to},
        leg::{self, ScriptedMove},
        presentation::{apply_relay_faction, apply_relay_npc_flags, apply_relay_unit_flags},
        quest_releases::leader_in_range,
    },
    quest,
};
use lyracore_shared::constants::unit_flags::IMMUNE_TO_NPC;
use std::f32::consts::{FRAC_PI_2, TAU};

pub(super) const SHAY: u32 = 7774;
pub(super) const TOOGA: u32 = 5955;
const BELL: u32 = 11402;

#[derive(spacetimedb::SpacetimeType, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Following,
    Wandering,
    Reunion(u8),
    Departing,
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy)]
pub struct Escort {
    pub player: u64,
    pub stage: Stage,
    pub last_ms: u64,
    pub leader_ms: u64,
    pub remaining_ms: u64,
}

fn destination(entry: u32, fighting: bool) -> Option<(u32, u32, f32)> {
    match entry {
        SHAY => Some((2845, 7765, 20.)),
        TOOGA if !fighting => Some((1560, 6015, 5.)),
        _ => None,
    }
}

fn follow(ctx: &ReducerContext, unit: &WorldEntity, player: u64) {
    if let Some(leader) = ctx.db.game_world_entity().guid().find(player) {
        let distance: f32 = if unit.entry == SHAY { 5. } else { 2. };
        movement::follow(
            ctx,
            unit.guid,
            &leader,
            FollowInstruction {
                offset_bits: distance.to_bits(),
                angle_bits: FRAC_PI_2.to_bits(),
                random_angle: false,
            },
        );
    }
}

pub(super) fn spawn(ctx: &ReducerContext, unit: &WorldEntity) {
    forget(ctx, unit.guid);
    if unit.entry == SHAY {
        let _ = apply_relay_unit_flags(ctx, unit.guid, IMMUNE_TO_NPC, RelayFlagOperation::Add);
    }
}

pub(crate) fn accept(ctx: &ReducerContext, guid: u64, player: u64, entry: u32, quest: u32) {
    if destination(entry, false).is_none_or(|(id, _, _)| id != quest) {
        return;
    }
    let rows = ctx.db.game_creature_reaction();
    let Some(unit) = ctx.db.game_world_entity().guid().find(guid) else {
        return;
    };
    if unit.dead || unit.target_guid != 0 || rows.creature_guid().find(guid).is_some() {
        return;
    }
    let now = time::now_ms(ctx);
    let mut row = reaction(
        ctx,
        &unit,
        if entry == SHAY {
            now + 910000
        } else {
            u64::MAX
        },
        None,
    );
    row.escort = Some(Escort {
        player,
        stage: Stage::Following,
        last_ms: now,
        leader_ms: 2500,
        remaining_ms: if entry == SHAY {
            30000
        } else {
            speech_delay(ctx)
        },
    });
    rows.insert(row);
    if entry == SHAY {
        say_to(ctx, guid, 3921, 0);
        let _ = apply_relay_unit_flags(ctx, guid, IMMUNE_TO_NPC, RelayFlagOperation::Remove);
    }
    let _ = apply_relay_npc_flags(ctx, guid, u32::MAX, RelayFlagOperation::Remove);
    let _ = apply_relay_faction(ctx, guid, if entry == SHAY { 10 } else { 290 }, false);
    follow(ctx, &unit, player);
}

fn speech_delay(ctx: &ReducerContext) -> u64 {
    30001 + ctx.random::<u64>() % 30001
}

pub(super) fn died(ctx: &ReducerContext, guid: u64, entry: u32) {
    let Some(escort) = ctx
        .db
        .game_creature_reaction()
        .creature_guid()
        .find(guid)
        .and_then(|r| r.escort)
    else {
        return;
    };
    if !matches!(escort.stage, Stage::Following | Stage::Wandering) {
        return;
    }
    if let Some((quest, _, _)) = destination(entry, false) {
        quest::fail_script_group(ctx, escort.player, quest);
    }
}

pub(super) fn bell(ctx: &ReducerContext, unit: &WorldEntity, caster: u64, id: u32) {
    if id != BELL
        || !ctx
            .db
            .game_world_entity()
            .guid()
            .find(caster)
            .is_some_and(|p| p.is_player())
    {
        return;
    }
    let rows = ctx.db.game_creature_reaction();
    let Some(mut row) = rows.creature_guid().find(unit.guid) else {
        return;
    };
    let Some(mut escort) = row.escort else { return };
    if escort.stage == Stage::Departing {
        return;
    }
    escort.stage = Stage::Following;
    escort.remaining_ms = 60000;
    escort.last_ms = time::now_ms(ctx);
    row.escort = Some(escort);
    rows.creature_guid().update(row);
    stop(ctx, unit.guid);
    follow(ctx, unit, escort.player);
    say_to(
        ctx,
        unit.guid,
        [3914, 3913, 3916][ctx.random::<u32>() as usize % 3],
        0,
    );
}

fn stop(ctx: &ReducerContext, guid: u64) {
    movement::stop_follow(ctx, guid);
    if let Some(mut actor) = ctx.db.game_world_entity().guid().find(guid) {
        leg::stop(ctx, &mut actor);
        actor.leg_ends_ms = 0;
        actor.update(ctx);
    }
}

fn walk(ctx: &ReducerContext, guid: u64, to: (f32, f32, f32), point: u32) {
    let _ = ScriptedMove {
        to,
        run: false,
        travel_ms: 0,
        pathfinding: true,
        inform_point: Some(point),
    }
    .start(ctx, guid);
}

fn wander(ctx: &ReducerContext, unit: &WorldEntity) {
    stop(ctx, unit.guid);
    say_to(ctx, unit.guid, 3918, 0);
    say_to(
        ctx,
        unit.guid,
        [3912, 3907, 3909, 3911][ctx.random::<u32>() as usize % 4],
        0,
    );
    let at = world::position(ctx, unit);
    let (sin, cos) = (ctx.random::<f32>() * TAU).sin_cos();
    let r = 25. + ctx.random::<f32>() * 15.;
    let (x, y) = (at.x + cos * r, at.y + sin * r);
    let z = crate::terrain::snap_z(ctx, unit.map_id, unit.instance_id, x, y, at.z);
    walk(ctx, unit.guid, (x, y, z), 1);
}

fn meet(ctx: &ReducerContext, unit: &WorldEntity, player: u64) -> Option<u64> {
    let (quest, entry, distance) = destination(unit.entry, unit.target_guid != 0)?;
    let npc = ctx
        .db
        .game_world_entity()
        .by_entry()
        .filter(entry)
        .filter(|n| {
            !n.dead
                && crate::helpers::in_same_partition(n, unit.map_id, unit.instance_id)
                && world::distance_sq(ctx, unit, n)
                    < (distance + bounding_radius(ctx, unit) + bounding_radius(ctx, n)).powi(2)
        })
        .min_by_key(|n| n.guid)?;
    stop(ctx, unit.guid);
    if unit.entry == SHAY || quest::quest_is_incomplete(ctx, player, quest) {
        quest::group_event_happened(ctx, player, unit, quest);
    }
    if unit.entry == SHAY {
        say_to(ctx, unit.guid, 3917, 0);
        say_to(ctx, npc.guid, 3922, 0);
        let at = world::position(ctx, unit);
        let to = world::position(ctx, &npc);
        let (sin, cos) = (at.y - to.y).atan2(at.x - to.x).sin_cos();
        let distance = 5. + bounding_radius(ctx, unit) + bounding_radius(ctx, &npc);
        walk(
            ctx,
            unit.guid,
            (to.x + cos * distance, to.y + sin * distance, to.z),
            0,
        );
    }
    Some(npc.guid)
}

fn reunion(ctx: &ReducerContext, guid: u64, torta: u64, step: u8) -> Stage {
    let speaker = if step.is_multiple_of(2) { guid } else { torta };
    say_to(
        ctx,
        speaker,
        [2137, 2138, 2139, 2140, 2141, 2145][step as usize],
        0,
    );
    if step == 5 {
        walk(ctx, guid, (-7032.6646, -4906.199, -1.606446), 1);
        Stage::Departing
    } else {
        Stage::Reunion(step + 1)
    }
}

pub(crate) fn arrived(ctx: &ReducerContext, unit: &WorldEntity, point: u32) {
    if unit.entry == TOOGA
        && point == 1
        && ctx
            .db
            .game_creature_reaction()
            .creature_guid()
            .find(unit.guid)
            .and_then(|r| r.escort)
            .is_some_and(|e| e.stage == Stage::Departing)
    {
        disappear(ctx, unit.guid);
    }
}

fn elapsed(escort: &mut Escort, now: u64, fighting: bool) -> bool {
    let diff = now.saturating_sub(escort.last_ms);
    escort.last_ms = now;
    if fighting {
        return false;
    }
    escort.leader_ms = escort.leader_ms.saturating_sub(diff);
    escort.remaining_ms = escort.remaining_ms.saturating_sub(diff);
    escort.remaining_ms == 0
}

pub(super) fn update(
    ctx: &ReducerContext,
    mut row: CreatureReaction,
    unit: &WorldEntity,
    now: u64,
) {
    let Some(mut escort) = row.escort else { return };
    let guid = unit.guid;
    if now >= row.due_ms {
        disappear(ctx, guid);
        return;
    }
    let due = elapsed(&mut escort, now, unit.target_guid != 0);
    match escort.stage {
        Stage::Departing => return,
        Stage::Reunion(step) => {
            if due {
                let Some(npc) = row
                    .linked_unit
                    .and_then(|id| ctx.db.game_world_entity().guid().find(id))
                    .filter(|n| !n.dead)
                else {
                    disappear(ctx, guid);
                    return;
                };
                escort.stage = reunion(ctx, guid, npc.guid, step);
                escort.remaining_ms = 5001;
            }
        }
        Stage::Following | Stage::Wandering => {
            if escort.leader_ms == 0 {
                let Some(leader) = leader_in_range(ctx, unit, escort.player).filter(|&id| {
                    quest::quest_is_incomplete(
                        ctx,
                        id,
                        if unit.entry == SHAY { 2845 } else { 1560 },
                    )
                }) else {
                    disappear(ctx, guid);
                    return;
                };
                if escort.stage == Stage::Following
                    && (leader != escort.player || movement::script_follow(ctx, unit).is_none())
                {
                    follow(ctx, unit, leader);
                }
                escort.player = leader;
                escort.leader_ms = 301;
            }
            if let Some(npc) = meet(ctx, unit, escort.player) {
                if unit.entry == SHAY {
                    row.due_ms = now + 30000;
                    escort.stage = Stage::Departing;
                } else {
                    row.linked_unit = Some(npc);
                    escort.stage = Stage::Reunion(0);
                    escort.remaining_ms = 6002;
                }
            } else if due && escort.stage == Stage::Following {
                if unit.entry == SHAY {
                    wander(ctx, unit);
                    escort.stage = Stage::Wandering;
                } else {
                    say_to(ctx, guid, 2221 + ctx.random::<u32>() % 8, escort.player);
                    escort.remaining_ms = speech_delay(ctx);
                }
            }
        }
    }
    row.escort = Some(escort);
    ctx.db.game_creature_reaction().creature_guid().update(row);
}

#[test]
fn shay_pauses_the_wander_clock_in_combat_and_can_reach_rockbiter_while_paused() {
    let mut escort = Escort {
        player: 42,
        stage: Stage::Following,
        last_ms: 100,
        leader_ms: 2500,
        remaining_ms: 30000,
    };
    assert!(!elapsed(&mut escort, 10100, true));
    assert!(!elapsed(&mut escort, 40099, false));
    assert!(elapsed(&mut escort, 40100, false));
    assert_eq!(destination(SHAY, true), Some((2845, 7765, 20.)));
}

#[test]
fn tooga_requires_torta_at_interaction_distance_out_of_combat() {
    assert_eq!(destination(5955, true), None);
    assert_eq!(destination(5955, false), Some((1560, 6015, 5.)));
    assert_eq!(destination(6015, false), None);
}
