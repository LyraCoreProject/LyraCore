//! vmangos d9173eca blackrock_depths.h and instance_blackrock_depths.cpp::SetData.
use lyracore_package_delta::packed_gameobject_spawn_guid;
use spacetimedb::ReducerContext;

use super::{
    get_encounter_state, notify, upsert_state_row, EncounterBinding, EncounterSignal,
    ENCOUNTER_DONE, ENCOUNTER_FAILED, ENCOUNTER_IN_PROGRESS, ENCOUNTER_NOT_STARTED,
    RESERVED_ENCOUNTER_ID_BIT,
};
use crate::{game_gameobject, game_world_entity, GameObject, WorldEntity};

const MAP: u32 = 230;
pub(crate) const DOOMREL: u32 = 9039;
const ENTRANCE: u32 = 170576;
const EXIT: u32 = 170577;
const CHEST_SPAWN: u64 = packed_gameobject_spawn_guid(399065);
// SetData passes HOUR * IN_MILLISECONDS straight through DoRespawnGameObject
// to GameObject::SetRespawnTime, which adds the argument to time(nullptr).
const CHEST_SECONDS: u32 = 3600 * 1000;

// Above the 24-bit creature entries used by the reserved HP keys.
const BRD: u32 = RESERVED_ENCOUNTER_ID_BIT | (1 << 24) | (MAP << 8);
const TOMB: u32 = BRD | 3;
const LYCEUM: u32 = BRD | 4;

pub(crate) fn challenge_available(ctx: &ReducerContext, npc: &WorldEntity) -> bool {
    npc.entry == DOOMREL
        && npc.map_id == MAP
        && npc.instance_id != 0
        && crate::instance::run_is_live(ctx, npc.instance_id, MAP)
        && get_encounter_state(ctx, npc.instance_id, TOMB) == ENCOUNTER_NOT_STARTED
}

pub(crate) fn challenge(ctx: &ReducerContext, guid: u64) -> Result<(), String> {
    let boss = ctx
        .db
        .game_world_entity()
        .guid()
        .find(guid)
        .filter(|c| !c.dead && !c.is_player() && challenge_available(ctx, c))
        .ok_or_else(|| "Doom'rel is unavailable for a challenge".to_string())?;
    notify(
        ctx,
        &boss,
        EncounterBinding::BlackrockDepthsTombOfSeven,
        EncounterSignal::Begin,
    )
}

pub(crate) fn boss_event(ctx: &ReducerContext, guid: u64, signal: EncounterSignal) {
    let Some(boss) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(guid)
        .filter(|c| c.entry == DOOMREL && c.map_id == MAP && c.instance_id != 0)
    else {
        return;
    };
    if let Err(error) = notify(
        ctx,
        &boss,
        EncounterBinding::BlackrockDepthsTombOfSeven,
        signal,
    ) {
        spacetimedb::log::warn!("Doom'rel {signal:?}: {error}");
    }
}

struct Transition {
    state: u8,
    entrance: Option<bool>,
}

fn tomb(previous: u8, signal: EncounterSignal, entry: u32) -> Option<Transition> {
    use EncounterSignal::*;
    let (state, entrance) = match signal {
        Begin => (ENCOUNTER_IN_PROGRESS, Some(false)),
        Fail => (
            ENCOUNTER_FAILED,
            (previous == ENCOUNTER_IN_PROGRESS).then_some(true),
        ),
        Complete => (ENCOUNTER_DONE, Some(true)),
        Reset => (ENCOUNTER_NOT_STARTED, None),
        _ => return None,
    };
    // boss_doomrelAI::UpdateAI resets FAIL to NOT_STARTED before the next challenge.
    let state = if state == ENCOUNTER_FAILED && entry == DOOMREL {
        ENCOUNTER_NOT_STARTED
    } else {
        state
    };
    Some(Transition { state, entrance })
}

pub(super) fn apply(
    ctx: &ReducerContext,
    source: &WorldEntity,
    binding: EncounterBinding,
    signal: EncounterSignal,
) -> Result<(), String> {
    let instance = source.instance_id;
    if binding == EncounterBinding::BlackrockDepthsLyceum {
        // The six EventAI home commands set field 4 to FAIL. No door effects.
        if signal != EncounterSignal::Fail || !matches!(source.entry, 9034..=9038 | 9040) {
            return Err("invalid Lyceum home notification".into());
        }
        upsert_state_row(ctx, instance, LYCEUM, ENCOUNTER_FAILED, 0);
        return Ok(());
    }
    let previous = get_encounter_state(ctx, instance, TOMB);
    let change =
        tomb(previous, signal, source.entry).ok_or_else(|| "invalid Tomb signal".to_string())?;
    if let Some(open) = change.entrance {
        set_door(ctx, instance, ENTRANCE, open);
    }
    if change.state == ENCOUNTER_DONE {
        set_door(ctx, instance, EXIT, true);
        // An absent or already visible chest must not prevent completion or refresh its timer.
        if let Err(error) =
            crate::gameobject::summon_from_relay(ctx, (MAP, instance), CHEST_SPAWN, CHEST_SECONDS)
        {
            spacetimedb::log::debug!("Tomb chest in instance {instance}: {error}");
        }
    }
    upsert_state_row(ctx, instance, TOMB, change.state, 0);
    Ok(())
}

fn set_door(ctx: &ReducerContext, instance: u64, entry: u32, open: bool) {
    for mut door in ctx
        .db
        .game_gameobject()
        .by_template_scope()
        .filter((entry, MAP, instance))
    {
        door.state = u8::from(open);
        door.respawn_at_micros = 0;
        door.update(ctx);
    }
}

pub(crate) fn restore_exit(ctx: &ReducerContext, door: &mut GameObject) {
    if door.template_entry == EXIT
        && door.map_id == MAP
        && door.instance_id != 0
        && get_encounter_state(ctx, door.instance_id, TOMB) == ENCOUNTER_DONE
    {
        door.state = 1;
        door.respawn_at_micros = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use EncounterSignal::*;

    #[test]
    fn tomb_failure_reopens_only_an_active_attempt() {
        let begin = tomb(ENCOUNTER_NOT_STARTED, Begin, DOOMREL).unwrap();
        assert_eq!(begin.entrance, Some(false));
        let home = tomb(begin.state, Fail, DOOMREL).unwrap();
        assert_eq!(home.state, ENCOUNTER_NOT_STARTED);
        assert_eq!(home.entrance, Some(true));
        let fail = tomb(begin.state, Fail, 9034).unwrap();
        assert_eq!(fail.state, ENCOUNTER_FAILED);
        assert_eq!(fail.entrance, Some(true));
        for state in [fail.state, ENCOUNTER_NOT_STARTED, ENCOUNTER_DONE] {
            assert_eq!(tomb(state, Fail, DOOMREL).unwrap().entrance, None);
        }
        let reset = tomb(fail.state, Reset, DOOMREL).unwrap();
        assert_eq!(reset.state, ENCOUNTER_NOT_STARTED);
        assert_eq!(reset.entrance, None);
        let done = tomb(
            tomb(reset.state, Begin, DOOMREL).unwrap().state,
            Complete,
            DOOMREL,
        )
        .unwrap();
        assert_eq!(done.state, ENCOUNTER_DONE);
        assert_eq!(done.entrance, Some(true));
        assert!(tomb(begin.state, InterruptAvatarSuppression, DOOMREL).is_none());
    }
}
