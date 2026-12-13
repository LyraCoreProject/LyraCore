//! vmangos d9173eca blackrock_depths.h and instance_blackrock_depths.cpp::SetData.
use lyracore_package_delta::packed_gameobject_spawn_guid;
use spacetimedb::ReducerContext;

use super::{
    get_encounter_state, notify, upsert_state_row, EncounterBinding, EncounterSignal,
    ENCOUNTER_DONE, ENCOUNTER_FAILED, ENCOUNTER_IN_PROGRESS, ENCOUNTER_NOT_STARTED,
    RESERVED_ENCOUNTER_ID_BIT,
};
use crate::{game_creature_spawn, game_gameobject, game_world_entity, GameObject, WorldEntity};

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
const IRON_HALL: u32 = BRD | 5;
const RELIC_COFFER: u32 = BRD | 7;
const GOLEM_NORTH: u32 = 170573;
const GOLEM_SOUTH: u32 = 170574;
const THRONE: u32 = 170575;
pub(crate) const MAGMUS: u32 = 9938;
pub(crate) const DOOMGRIP: u32 = 9476;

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

pub(crate) fn boss_event(ctx: &ReducerContext, boss: &WorldEntity, signal: EncounterSignal) {
    if boss.map_id != MAP || boss.instance_id == 0 {
        return;
    }
    let instance = boss.instance_id;
    match boss.entry {
        // The gossip challenge alone can begin the Tomb.
        DOOMREL if signal != EncounterSignal::Begin => {
            if let Err(error) = notify(
                ctx,
                boss,
                EncounterBinding::BlackrockDepthsTombOfSeven,
                signal,
            ) {
                spacetimedb::log::warn!("Doom'rel {signal:?}: {error}");
            }
        }
        MAGMUS if crate::instance::run_is_live(ctx, instance, MAP) => {
            let Some(state) = iron_hall(get_encounter_state(ctx, instance, IRON_HALL), signal)
            else {
                return;
            };
            upsert_state_row(ctx, instance, IRON_HALL, state, 0);
            golem_doors(ctx, instance, state != ENCOUNTER_IN_PROGRESS);
            if state == ENCOUNTER_DONE {
                set_door(ctx, instance, THRONE, true);
                replace_princess(ctx, instance);
            }
        }
        DOOMGRIP
            if signal == EncounterSignal::Complete
                && crate::instance::run_is_live(ctx, instance, MAP) =>
        {
            set_door(ctx, instance, 174553, true);
        }
        _ => {}
    }
}

fn iron_hall(previous: u8, signal: EncounterSignal) -> Option<u8> {
    if previous == ENCOUNTER_DONE {
        return None;
    }
    match signal {
        EncounterSignal::Begin => Some(ENCOUNTER_IN_PROGRESS),
        EncounterSignal::Fail if previous == ENCOUNTER_IN_PROGRESS => Some(ENCOUNTER_FAILED),
        EncounterSignal::Complete => Some(ENCOUNTER_DONE),
        _ => None,
    }
}

fn party_rewarded(
    players: impl Iterator<Item = (u64, u8)>,
    rewarded: impl Fn(u64, u32) -> bool,
) -> bool {
    use lyracore_shared::faction::{team_for_race, TEAM_HORDE};
    let mut present = false;
    for (guid, race) in players {
        present = true;
        let quest = if team_for_race(race) == TEAM_HORDE {
            4003
        } else {
            4362
        };
        if !rewarded(guid, quest) {
            return false;
        }
    }
    present
}

fn replace_princess(ctx: &ReducerContext, instance: u64) {
    let players = ctx
        .db
        .game_world_entity()
        .by_cell()
        .filter((MAP, instance))
        .filter(|unit| unit.is_player())
        .map(|unit| (unit.guid, unit.race()));
    if !party_rewarded(players, |guid, quest| {
        crate::quest::character_quest_row(ctx, guid, quest).is_some_and(|q| q.rewarded)
    }) {
        return;
    }
    if let Some(moira) = living(ctx, instance, 8929) {
        if let Err(error) = crate::creatures::presentation::update_entry(ctx, moira.guid, 10076) {
            spacetimedb::log::warn!("Moira in instance {instance}: {error}");
        }
    }
}

fn living(ctx: &ReducerContext, instance: u64, entry: u32) -> Option<WorldEntity> {
    ctx.db
        .game_world_entity()
        .by_entry()
        .filter(entry)
        .find(|c| !c.dead && c.instance_id == instance && c.map_id == MAP)
}

fn golem_doors(ctx: &ReducerContext, instance: u64, open: bool) {
    for entry in [GOLEM_NORTH, GOLEM_SOUTH] {
        set_door(ctx, instance, entry, open);
    }
}

fn light_brazier(previous: u8) -> u8 {
    match previous {
        ENCOUNTER_IN_PROGRESS | ENCOUNTER_DONE => ENCOUNTER_DONE,
        _ => ENCOUNTER_IN_PROGRESS,
    }
}

fn complete_lyceum(ctx: &ReducerContext, instance: u64) {
    golem_doors(ctx, instance, true);
    let Some(magmus) = living(ctx, instance, MAGMUS) else {
        return;
    };
    let at = crate::world::position(ctx, &magmus);
    // broadcast_text 5430, World Source 46417908.
    let _ = crate::chat::apply_send_chat_to(ctx, magmus, 0, crate::chat::CHAT_YELL, 0,
        "Emperor Thaurissan does not wish to be disturbed! Turn back now or face your doom, weak mortals!".into());
    for guard in ctx.db.game_world_entity().by_entry().filter(8901u32) {
        if guard.map_id == MAP
            && guard.instance_id == instance
            && at.dist_sq(&crate::world::position(ctx, &guard)) <= 400.0 * 400.0
        {
            if let Some(mut spawn) = ctx.db.game_creature_spawn().guid().find(guard.guid) {
                spawn.set_respawn_secs(4 * 86400);
                ctx.db.game_creature_spawn().guid().update(spawn);
            }
        }
    }
}

pub(crate) fn object_used(
    ctx: &ReducerContext,
    user: &WorldEntity,
    object: &GameObject,
    script: &str,
) {
    let instance = object.instance_id;
    if object.map_id != MAP
        || instance == 0
        || user.map_id != MAP
        || user.instance_id != instance
        || !crate::instance::run_is_live(ctx, instance, MAP)
    {
        return;
    }
    match script {
        "go_shadowforge_brazier" => {
            let next = light_brazier(get_encounter_state(ctx, instance, LYCEUM));
            upsert_state_row(ctx, instance, LYCEUM, next, 0);
            if next == ENCOUNTER_DONE {
                complete_lyceum(ctx, instance);
            }
        }
        "go_relic_coffer_door" => {
            let Some((state, count)) =
                open_coffer(super::get_encounter_data(ctx, instance, RELIC_COFFER))
            else {
                return;
            };
            upsert_state_row(ctx, instance, RELIC_COFFER, state, count);
            if state == ENCOUNTER_DONE {
                summon_watchman(ctx, user);
            }
        }
        _ => {}
    }
}

fn open_coffer(opened: u32) -> Option<(u8, u32)> {
    match opened {
        0..=10 => Some((ENCOUNTER_NOT_STARTED, opened + 1)),
        11 => Some((ENCOUNTER_DONE, 12)),
        _ => None,
    }
}

fn summon_watchman(ctx: &ReducerContext, user: &WorldEntity) {
    use crate::creatures::{
        eventai::mobility::SummonDespawn, place_temporary_summon, SummonLocation,
    };
    let guid = match place_temporary_summon(
        ctx,
        user,
        DOOMGRIP,
        SummonLocation {
            x: 819.45,
            y: -348.96,
            z: -50.49,
            orientation: 0.35,
            lifetime_ms: 300_000,
            despawn: SummonDespawn::TimedOrDead,
        },
    ) {
        Ok(guid) => guid,
        Err(error) => {
            spacetimedb::log::warn!("Watchman Doomgrip: {error}");
            return;
        }
    };
    if let Some(watchman) = ctx.db.game_world_entity().guid().find(guid) {
        let _ = crate::chat::apply_send_chat_to(
            ctx,
            watchman,
            user.guid,
            crate::chat::CHAT_YELL,
            0,
            "Don't let them take the moutain hearth!".into(),
        );
    }
    crate::combat::arm_creature_engagement(ctx, guid, user.guid, false);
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

pub(crate) fn restore_door(ctx: &ReducerContext, door: &mut GameObject) {
    let encounter = match door.template_entry {
        EXIT => TOMB,
        GOLEM_NORTH | GOLEM_SOUTH => LYCEUM,
        THRONE => IRON_HALL,
        _ => return,
    };
    if door.map_id == MAP
        && door.instance_id != 0
        && get_encounter_state(ctx, door.instance_id, encounter) == ENCOUNTER_DONE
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
    fn the_twelfth_coffer_alone_calls_doomgrip() {
        let mut opened = 0;
        for _ in 0..11 {
            let (state, next) = open_coffer(opened).unwrap();
            assert_eq!(state, ENCOUNTER_NOT_STARTED);
            opened = next;
        }
        let (state, total) = open_coffer(opened).unwrap();
        assert_eq!((state, total), (ENCOUNTER_DONE, 12));
        assert_eq!(open_coffer(total), None);
    }

    #[test]
    fn lyceum_needs_two_lights_after_a_reset() {
        for start in [ENCOUNTER_NOT_STARTED, ENCOUNTER_FAILED] {
            let first = light_brazier(start);
            assert_eq!(first, ENCOUNTER_IN_PROGRESS);
            assert_eq!(light_brazier(first), ENCOUNTER_DONE);
        }
        assert_eq!(light_brazier(ENCOUNTER_DONE), ENCOUNTER_DONE);
    }

    #[test]
    fn iron_hall_can_retry_until_magmus_dies() {
        assert_eq!(iron_hall(ENCOUNTER_NOT_STARTED, Fail), None);
        let start = iron_hall(ENCOUNTER_NOT_STARTED, Begin).unwrap();
        assert_eq!(start, ENCOUNTER_IN_PROGRESS);
        let wipe = iron_hall(start, Fail).unwrap();
        assert_eq!(wipe, ENCOUNTER_FAILED);
        assert_eq!(iron_hall(wipe, Begin), Some(start));
        assert_eq!(iron_hall(start, Complete), Some(ENCOUNTER_DONE));
        assert_eq!(iron_hall(ENCOUNTER_DONE, Fail), None);
    }

    #[test]
    fn moira_requires_every_present_players_faction_reward() {
        let party = [(1, 1), (2, 2), (3, 8)];
        let rewarded = |guid, quest| matches!((guid, quest), (1, 4362) | (2 | 3, 4003));
        assert!(party_rewarded(party.into_iter(), rewarded));
        assert!(!party_rewarded(std::iter::empty(), rewarded));
        for missing in 1..=3 {
            let partial = |guid, quest| guid != missing && rewarded(guid, quest);
            assert!(!party_rewarded(party.into_iter(), partial));
        }
    }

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
