//! Which of the creatures that never sleep on the Reference Server may sleep. The imported world
//! decides: nothing a group does by itself may last, or carry further than a player can see.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use lyracore_shared::chat::broadcast_chat;
use lyracore_shared::constants::{creature_spawn_flags::ACTIVE, npc_flags::QUESTGIVER};
use lyracore_shared::eventai::ScriptTable;
use spacetimedb::{ReducerContext, Timestamp};

use crate::creatures::cycle::Waypoint;
use crate::creatures::eventai::relay::{current_steps, RelayInstruction, RelaySubject};
use crate::creatures::eventai::tables::{
    game_creature_ai_broadcast_text, game_creature_ai_definition,
};
use crate::creatures::eventai::{
    CreatureInstruction, EventCondition, InstructionTarget, ScriptSound, SpeechMode,
};
use crate::creatures::{patrol, MOVEMENT_RANDOM, MOVEMENT_WAYPOINT};
use crate::{game_creature_spawn, game_creature_template, game_creature_waypoint, CreatureSpawn};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Rest {
    /// It acts without a player, or it was never kept awake.
    Never,
    /// It stands or wanders, so its cell can wake it as any other creature.
    InPlace,
    /// It walks a route, which goes on by the clock.
    OnRoute,
}

/// What [`read`] said of each group, by its leader.
#[derive(Default)]
struct Verdicts {
    of: HashMap<u64, Rest>,
    /// The last call that gave a spawn a new life. It can be undone, so nothing that it reads is held.
    reborn_in: Option<Timestamp>,
}

impl Verdicts {
    fn forget_group(&mut self, call: Timestamp, leader: u64) {
        self.of.remove(&leader);
        self.reborn_in = Some(call);
    }

    fn hold(&mut self, call: Timestamp, leader: u64, rest: Rest) {
        if self.reborn_in != Some(call) {
            self.of.insert(leader, rest);
        }
    }
}

thread_local! {
    static VERDICTS: RefCell<Verdicts> = RefCell::default();
}

/// Call this when imported creature data changed.
pub(super) fn forget() {
    VERDICTS.take();
}

pub(super) fn forget_group(call: Timestamp, leader: u64) {
    VERDICTS.with_borrow_mut(|held| held.forget_group(call, leader));
}

pub(super) fn rest_of(ctx: &ReducerContext, leader: u64) -> Rest {
    super::settle_import(ctx.timestamp);
    if let Some(rest) = VERDICTS.with_borrow(|held| held.of.get(&leader).copied()) {
        return rest;
    }
    let rest = read(ctx, leader);
    VERDICTS.with_borrow_mut(|held| held.hold(ctx.timestamp, leader, rest));
    rest
}

fn read(ctx: &ReducerContext, leader: u64) -> Rest {
    let spawns = ctx.db.game_creature_spawn();
    let slot = patrol::slot(ctx, leader).filter(|slot| slot.moves_in_formation());
    // A spawn acts as any entry that its population can give it.
    let group: Vec<CreatureSpawn> = match slot {
        Some(slot) => patrol::members(ctx, 0, slot.leader_guid)
            .into_iter()
            .flat_map(|member| {
                let copies = spawns.by_source_guid().filter(member.source_guid);
                let authored = spawns.guid().find(member.source_guid);
                authored.into_iter().chain(copies).collect::<Vec<_>>()
            })
            .filter(|spawn| spawn.instance_id == 0)
            .collect(),
        None => spawns.guid().find(leader).into_iter().collect(),
    };
    let open_world = |spawn: &CreatureSpawn| {
        spawn.instance_id == 0
            && matches!(spawn.map_id, 0 | 1)
            && (spawn.guid != leader || spawn.movement_type <= MOVEMENT_WAYPOINT)
            && !crate::creatures::eventai::edges::active_spawn_wakes_cells(0, spawn.entry)
    };
    if group.is_empty() || !group.iter().all(open_world) {
        return Rest::Never;
    }
    let route = match spawns.guid().find(leader) {
        Some(spawn) if spawn.movement_type != MOVEMENT_RANDOM => route(ctx, leader),
        _ => Vec::new(),
    };
    let rest = if route.len() < 2 {
        Rest::InPlace
    } else {
        Rest::OnRoute
    };
    // An escort goes on when its player falls behind.
    let gives_quests = |spawn: &CreatureSpawn| {
        ctx.db
            .game_creature_template()
            .entry()
            .find(spawn.entry)
            .is_none_or(|template| template.npc_flags & QUESTGIVER != 0)
    };
    let quiet = route.iter().all(|point| {
        point.wander_yd == 0.0
            && script_of(point).is_none_or(|relay| shows_relay(ctx, relay, &mut HashSet::new()))
    }) && group
        .iter()
        .all(|spawn| acts_quietly(ctx, spawn, rest == Rest::OnRoute))
        && (rest == Rest::OnRoute || !group.iter().any(gives_quests));
    if quiet {
        rest
    } else {
        Rest::Never
    }
}

pub(super) fn is_active_spawn(ctx: &ReducerContext, spawn: &CreatureSpawn) -> bool {
    spawn.spawn_flags & ACTIVE != 0
        || patrol::slot(ctx, spawn.guid).is_some_and(|slot| slot.moves_in_formation())
}

pub(super) fn route(ctx: &ReducerContext, leader: u64) -> Vec<Waypoint> {
    let mut route: Vec<_> = ctx
        .db
        .game_creature_waypoint()
        .by_creature()
        .filter(&leader)
        .map(|row| patrol::waypoint(&row))
        .collect();
    route.sort_unstable_by_key(|point| point.id);
    route
}

fn script_of(point: &Waypoint) -> Option<u32> {
    ScriptTable::CreatureMovement.relay_id(point.script_id)
}

/// Whether the point's script makes its creature run or walk from there.
pub(super) fn gait_at(ctx: &ReducerContext, point: &Waypoint) -> Option<bool> {
    let steps = current_steps(ctx, script_of(point)?)?;
    steps.iter().rev().find_map(|step| match &step.instruction {
        RelayInstruction::SetRun(run) if step.participants.source == RelaySubject::Source => {
            Some(run.enabled)
        }
        _ => None,
    })
}

fn acts_quietly(ctx: &ReducerContext, spawn: &CreatureSpawn, on_route: bool) -> bool {
    let definitions = ctx.db.game_creature_ai_definition();
    let of_entry = definitions
        .by_entry()
        .filter(spawn.entry)
        .filter(|row| row.creature_guid == 0);
    let of_spawn = definitions.by_guid().filter(spawn.guid);
    of_entry
        .chain(of_spawn)
        .flat_map(|definition| definition.rules)
        .all(|rule| match rule.event {
            EventCondition::TimedOutOfCombat(_)
            | EventCondition::TimedGeneric(_)
            | EventCondition::OnReceiveEmote(_) => rule
                .instructions
                .iter()
                .all(|instruction| shows(ctx, instruction, on_route)),
            EventCondition::OutOfCombatSight(_)
            | EventCondition::OutOfCombatSightAny(_)
            | EventCondition::OnMovementInform(_)
            | EventCondition::OnScriptEvent(_)
            | EventCondition::FriendlyMissingAura(_) => false,
            // The others need a fight or a visitor, or run once as the creature comes up.
            _ => true,
        })
}

fn shows(ctx: &ReducerContext, instruction: &CreatureInstruction, on_route: bool) -> bool {
    match instruction {
        CreatureInstruction::Speak(line) => {
            matches!(
                line.mode,
                SpeechMode::Say | SpeechMode::Emote | SpeechMode::Whisper
            ) && line.broadcast_ids.iter().all(|&text| near_only(ctx, text))
        }
        CreatureInstruction::Emote(_)
        | CreatureInstruction::RandomEmote(_)
        | CreatureInstruction::TargetedEmote(_)
        | CreatureInstruction::SetPhase(_)
        | CreatureInstruction::IncrementPhase(_)
        | CreatureInstruction::CheckedIncrementPhase(_)
        | CreatureInstruction::RandomPhase(_)
        | CreatureInstruction::RandomPhaseRange(_)
        | CreatureInstruction::SetFacing(_)
        | CreatureInstruction::TurnTo(_)
        | CreatureInstruction::SetSheath(_)
        | CreatureInstruction::EmptyTextNoEffect
        | CreatureInstruction::MissingTextTemplateNoEffect(_) => true,
        CreatureInstruction::PlaySound(play) => sounds_near(play.sound),
        // A spell on itself waits as well as its text does. A pet that it brings keeps it awake.
        CreatureInstruction::Cast(cast) | CreatureInstruction::ForcedCast(cast) => {
            on_route && cast.target == InstructionTarget::SelfActor
        }
        CreatureInstruction::StartRelay(start) => {
            let mut seen = HashSet::new();
            start
                .relay_ids
                .iter()
                .all(|&relay| shows_relay(ctx, relay, &mut seen))
        }
        _ => false,
    }
}

fn shows_relay(ctx: &ReducerContext, relay: u32, seen: &mut HashSet<u32>) -> bool {
    if !seen.insert(relay) {
        return true;
    }
    let Some(steps) = current_steps(ctx, relay) else {
        return false;
    };
    steps.iter().all(|step| match &step.instruction {
        RelayInstruction::Talk(talk) => talk.broadcast_ids.iter().all(|&text| near_only(ctx, text)),
        RelayInstruction::TalkAs(line) => heard_near(line.chat_type),
        RelayInstruction::PlaySound(sound) => sounds_near(*sound),
        RelayInstruction::StartRelay(start) => shows_relay(ctx, start.relay_id, seen),
        RelayInstruction::StartChoices(choices) => choices
            .relay_ids
            .iter()
            .all(|&relay| shows_relay(ctx, relay, seen)),
        RelayInstruction::Emote(_)
        | RelayInstruction::TargetedEmote(_)
        | RelayInstruction::MoveTo(_)
        | RelayInstruction::SetRun(_)
        | RelayInstruction::SetFacing(_)
        | RelayInstruction::TurnToTarget
        | RelayInstruction::SetFailurePolicy(_) => true,
        _ => false,
    })
}

fn near_only(ctx: &ReducerContext, text: u32) -> bool {
    ctx.db
        .game_creature_ai_broadcast_text()
        .id()
        .find(text)
        .is_none_or(|line| heard_near(line.chat_type))
}

/// A yell carries 300 yards or through a whole zone, past players who do not wake the speaker.
fn heard_near(chat_type: u8) -> bool {
    use broadcast_chat::{CREATURE_TEXT_EMOTE, CREATURE_WHISPER, EMOTE, SAY};
    matches!(
        chat_type,
        SAY | EMOTE | CREATURE_TEXT_EMOTE | CREATURE_WHISPER
    )
}

fn sounds_near(sound: ScriptSound) -> bool {
    const IN_ZONE: u32 = 4;
    sound.flags & IN_ZONE == 0
}

#[test]
fn a_verdict_that_an_import_read_ends_with_its_call() {
    let call = spacetimedb::Timestamp::from_micros_since_unix_epoch;
    let hold = || VERDICTS.with_borrow_mut(|held| held.of.insert(7, Rest::OnRoute));
    super::forget_imported(call(1));
    hold();
    super::settle_import(call(1));
    assert_eq!(hold(), Some(Rest::OnRoute));
    super::settle_import(call(2));
    assert_eq!(hold(), None);
    super::settle_import(call(3));
    assert_eq!(hold(), Some(Rest::OnRoute));
}

#[test]
fn a_verdict_on_a_new_life_is_held_only_after_the_call_that_began_it() {
    let call = spacetimedb::Timestamp::from_micros_since_unix_epoch;
    let mut held = Verdicts::default();
    held.hold(call(1), 7, Rest::InPlace);
    held.forget_group(call(2), 7);
    held.hold(call(2), 7, Rest::OnRoute);
    assert!(held.of.is_empty());
    held.hold(call(3), 7, Rest::InPlace);
    assert_eq!(held.of.get(&7), Some(&Rest::InPlace));
}
