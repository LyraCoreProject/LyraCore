//! Temple of Ahn'Qiraj trigger 4047: vmangos d9173eca instance_temple_of_ahnqiraj.cpp
//! TwinsIntroDialogue, started by DoHandleTempleAreaTrigger once per Instance.
use crate::encounter::dungeons::dialogue;
use crate::{game_creature_spawn, game_world_entity, time, WorldEntity};
use spacetimedb::{reducer, table, ReducerContext, ScheduleAt, Table, TimeDuration};

pub(super) const TEMPLE: u32 = 531;
pub(super) const TWINS_TRIGGER: u32 = 4047;

const MASTERS_EYE: u32 = 15963;
const VEKNILASH: u32 = 15275;
const VEKLOR: u32 = 15276;
const EYE_FACING: f32 = 1.57;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    None,
    TurnEye,
    Rise,
    DespawnEye,
}

/// aIntroDialogue: speaker, broadcast text, the step's action and the delay to the next step.
/// The two event entries name no text here. vmangos passes their ids (1 and 2) to DoScriptText,
/// which makes the eye say broadcast text 1, an unrelated line; the Module does not repeat that.
const STEPS: [(u32, Option<u32>, Action, u32); 9] = [
    (MASTERS_EYE, Some(11700), Action::None, 2000),
    (MASTERS_EYE, None, Action::TurnEye, 1000),
    (MASTERS_EYE, None, Action::Rise, 5000),
    (VEKLOR, Some(11702), Action::DespawnEye, 7000),
    (VEKNILASH, Some(11706), Action::None, 8000),
    (VEKLOR, Some(11707), Action::None, 3000),
    (VEKNILASH, Some(11708), Action::None, 3000),
    (VEKLOR, Some(11709), Action::None, 3000),
    (VEKNILASH, Some(11710), Action::None, 0),
];

#[table(accessor = game_twins_intro, scheduled(advance_twins_intro))]
pub struct TwinsIntro {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
    pub instance_id: u64,
    pub step: u8,
}
crate::outside_table_catalog!(game_twins_intro);

/// GetSingleCreatureFromStorage: the Instance's creature of `entry`, living or dead.
fn creature(ctx: &ReducerContext, instance_id: u64, entry: u32) -> Option<WorldEntity> {
    ctx.db
        .game_world_entity()
        .by_entry()
        .filter(entry)
        .filter(|unit| {
            unit.map_id == TEMPLE && unit.instance_id == instance_id && !unit.is_player()
        })
        .min_by_key(|unit| unit.guid)
}

/// TwinsIntroDialogue::Start. Without the eye and both emperors no dialogue runs and the eye goes
/// a second later.
pub(super) fn start(ctx: &ReducerContext, instance_id: u64) {
    let eye = creature(ctx, instance_id, MASTERS_EYE);
    let cast_present = [VEKLOR, VEKNILASH]
        .into_iter()
        .all(|entry| creature(ctx, instance_id, entry).is_some());
    match eye {
        Some(_) if cast_present => step(ctx, instance_id, 0),
        Some(eye) => {
            let _ = crate::creatures::eventai::mobility::force_despawn(ctx, eye.guid, 1000);
            keep_gone(ctx, eye.guid);
        }
        None => {}
    }
}

/// DialogueHelper::DoNextDialogueStep, then the timer for the next step.
fn step(ctx: &ReducerContext, instance_id: u64, index: u8) {
    let Some(&(speaker, text, action, delay)) = STEPS.get(usize::from(index)) else {
        return;
    };
    if let (Some(text), Some(unit)) = (text, creature(ctx, instance_id, speaker)) {
        dialogue::say(ctx, unit, text);
    }
    act(ctx, instance_id, action);
    if delay != 0 {
        let now = time::now(ctx);
        let due = now
            .checked_add(TimeDuration::from_micros(i64::from(delay) * 1000))
            .unwrap_or(now);
        ctx.db.game_twins_intro().insert(TwinsIntro {
            scheduled_id: 0,
            scheduled_at: time::schedule_time(ctx, due),
            instance_id,
            step: index + 1,
        });
    }
}

/// TwinsIntroDialogue::JustDidDialogueStep, which does nothing once one of the three is missing.
fn act(ctx: &ReducerContext, instance_id: u64, action: Action) {
    if action == Action::None {
        return;
    }
    let (Some(mut eye), Some(veklor), Some(veknilash)) = (
        creature(ctx, instance_id, MASTERS_EYE),
        creature(ctx, instance_id, VEKLOR),
        creature(ctx, instance_id, VEKNILASH),
    ) else {
        return;
    };
    match action {
        Action::TurnEye => {
            crate::creatures::leg::face(ctx, &mut eye, EYE_FACING);
            eye.update(ctx);
        }
        Action::Rise => {
            use crate::creatures::presentation::apply_relay_stand_state;
            for emperor in [veklor.guid, veknilash.guid] {
                let _ = apply_relay_stand_state(ctx, emperor, 0);
            }
        }
        Action::DespawnEye => {
            crate::creatures::despawn_creature_entity(ctx, eye.guid);
            keep_gone(ctx, eye.guid);
        }
        Action::None => {}
    }
}

// OnCreatureCreate removes the eye again once the dialogue has started, so it never returns
// within the Instance.
fn keep_gone(ctx: &ReducerContext, guid: u64) {
    let spawns = ctx.db.game_creature_spawn();
    if let Some(mut spawn) = spawns.guid().find(guid) {
        spawn.respawn_at = time::timer_never(ctx);
        spawns.guid().update(spawn);
    }
}

#[reducer]
pub fn advance_twins_intro(ctx: &ReducerContext, timer: TwinsIntro) {
    if time::scheduler_authorized(ctx) {
        step(ctx, timer.instance_id, timer.step);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_twins_intro_follows_the_reference_dialogue_timings() {
        let mut at = 0;
        let mut lines = Vec::new();
        for (speaker, text, action, delay) in STEPS {
            lines.push((at, speaker, text, action));
            at += delay;
        }
        assert_eq!(
            lines,
            [
                (0, MASTERS_EYE, Some(11700), Action::None),
                (2000, MASTERS_EYE, None, Action::TurnEye),
                (3000, MASTERS_EYE, None, Action::Rise),
                (8000, VEKLOR, Some(11702), Action::DespawnEye),
                (15000, VEKNILASH, Some(11706), Action::None),
                (23000, VEKLOR, Some(11707), Action::None),
                (26000, VEKNILASH, Some(11708), Action::None),
                (29000, VEKLOR, Some(11709), Action::None),
                (32000, VEKNILASH, Some(11710), Action::None),
            ]
        );
        assert_eq!(STEPS.last().map(|step| step.3), Some(0));
    }
}
