//! vmangos d9173eca blackrock_depths.h and instance_blackrock_depths.cpp::SetData.
pub(crate) mod arena;
mod arena_route;
pub(crate) mod bar;
mod bar_route;
pub(crate) mod sequence;
pub(super) use sequence::clear_sequences;
use sequence::{later, walk, DepthsStep};
pub(crate) mod exploding_heart;
pub(crate) mod seven;
pub(crate) mod thunderbrew;

use lyracore_package_delta::packed_gameobject_spawn_guid;
use spacetimedb::ReducerContext;

use super::{
    get_encounter_state, notify, upsert_state_row, EncounterBinding, EncounterSignal,
    ENCOUNTER_DONE, ENCOUNTER_FAILED, ENCOUNTER_IN_PROGRESS, ENCOUNTER_NOT_STARTED,
    RESERVED_ENCOUNTER_ID_BIT,
};
use crate::{game_creature_spawn, game_gameobject, game_world_entity, GameObject, WorldEntity};

const MAP: u32 = 230;
pub(crate) const DAGRAN: u32 = 9019;
// DATA_PRINCESS keeps this spawn's GUID when Magmus's death changes her entry to 10076.
const PRINCESS: u64 = lyracore_package_delta::packed_creature_spawn_guid(8929, 47217);
pub(crate) const DOOMREL: u32 = 9039;
const ENTRANCE: u32 = 170576;
const EXIT: u32 = 170577;
const CHEST_SPAWN: u64 = packed_gameobject_spawn_guid(399065);
// SetData passes HOUR * IN_MILLISECONDS straight through DoRespawnGameObject
// to GameObject::SetRespawnTime, which adds the argument to time(nullptr).
const CHEST_SECONDS: u32 = 3600 * 1000;

// Above the 24-bit creature entries used by the reserved HP keys.
const BRD: u32 = RESERVED_ENCOUNTER_ID_BIT | (1 << 24) | (MAP << 8);
const VAULT: u32 = BRD | 1;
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
                replace_princess(ctx, boss);
            }
        }
        DAGRAN
            if signal == EncounterSignal::Complete
                && crate::instance::run_is_live(ctx, instance, MAP) =>
        {
            if let Some(guid) = crate::creatures::patrol::living_peer(ctx, boss, PRINCESS) {
                mourn_dagran(ctx, guid);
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

// boss_emperor_dagran_thaurissanAI::JustDied calls EnterEvadeMode even if she is idle.
fn mourn_dagran(ctx: &ReducerContext, guid: u64) {
    if let Err(error) = crate::creatures::presentation::apply_relay_faction(ctx, guid, 35, false) {
        spacetimedb::log::warn!("Moira {guid}: {error}");
        return;
    }
    crate::combat::swing::evade_one(ctx, guid);
    super::dungeons::dialogue::say_by_guid(ctx, guid, 5429);
}

fn replace_princess(ctx: &ReducerContext, magmus: &WorldEntity) {
    let instance = magmus.instance_id;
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
    if let Some(guid) = crate::creatures::patrol::living_peer(ctx, magmus, PRINCESS) {
        if let Err(error) = crate::creatures::presentation::update_entry(ctx, guid, 10076) {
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

// go_dark_keeper_portrait pairs each keeper with a different hint at the vault.
fn dark_keeper(state: u8, roll: u32) -> Option<(u32, u32, [f32; 4])> {
    if state == ENCOUNTER_DONE {
        return None;
    }
    let choices = [
        (9437, 164820, [815.60, -168.54, -49.75, 5.97]),
        (9438, 164821, [846.66, -317.18, -50.29, 3.90]),
        (9439, 164822, [963.27, -343.73, -71.74, 2.22]),
        (9441, 164823, [545.49, -162.49, -35.46, 5.86]),
        (9442, 164824, [681.52, -11.55, -60.06, 1.98]),
        (9443, 164825, [803.64, -248.00, -43.30, 2.60]),
    ];
    Some(choices[roll as usize % choices.len()])
}

crate::game_hook!(on_go_used, fn dark_keeper_portrait(ctx, payload) {
    let instance = payload.instance_id;
    if payload.go_entry != 164819 || instance == 0 || !crate::instance::run_is_live(ctx, instance, MAP) {
        return;
    }
    let Some(user) = ctx.db.game_world_entity().guid().find(payload.user_guid)
        .filter(|u| u.is_player() && u.map_id == MAP && u.instance_id == instance)
    else {
        return;
    };
    let Some((keeper, entry, [x, y, z, orientation])) =
        dark_keeper(get_encounter_state(ctx, instance, VAULT), ctx.random())
    else {
        return;
    };
    upsert_state_row(ctx, instance, VAULT, ENCOUNTER_DONE, keeper);
    if let Err(error) = crate::creatures::place_temporary_summon(ctx, &user, keeper,
        crate::creatures::SummonLocation {
            x, y, z, orientation, lifetime_ms: 0,
            despawn: crate::creatures::eventai::mobility::SummonDespawn::WithCorpse,
        })
    {
        spacetimedb::log::warn!("Dark Keeper {keeper}: {error}");
    }
    let portrait = crate::gameobject::script::ObjectSummon {
        entry,
        seconds: 0,
        x_bits: 831.54f32.to_bits(),
        y_bits: (-339.529f32).to_bits(),
        z_bits: (-46.682f32).to_bits(),
        orientation_bits: 0.802851f32.to_bits(),
    };
    if let Err(error) = portrait.place(ctx, user.guid) {
        spacetimedb::log::warn!("Dark Keeper portrait {entry}: {error}");
    }
});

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
    if signal != EncounterSignal::Fail || previous == ENCOUNTER_IN_PROGRESS {
        apply_tomb(ctx, instance, signal, change);
    }
    Ok(())
}

fn apply_tomb(ctx: &ReducerContext, instance: u64, signal: EncounterSignal, change: Transition) {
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
    seven::transition(ctx, instance, signal);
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
        161524 | 161523 => BRD,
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

// Spell::EffectDummy 27517 calls CustomSpellCasted on the original caster.
const THELDREN: u32 = BRD | 30;

pub(crate) fn begin_theldren(ctx: &ReducerContext, original: u64) {
    let Some(player) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(original)
        .filter(|p| p.is_player() && p.map_id == MAP && p.instance_id != 0)
    else {
        return;
    };
    if get_encounter_state(ctx, player.instance_id, THELDREN) == ENCOUNTER_NOT_STARTED {
        upsert_state_row(ctx, player.instance_id, THELDREN, ENCOUNTER_IN_PROGRESS, 0);
    }
}

fn arena_rewards(
    point: u32,
    challenge: u8,
    players: impl IntoIterator<Item = u64>,
    mut credit: impl FnMut(u64, u32),
) -> Option<(u32, u32)> {
    if point != 5 || challenge != ENCOUNTER_IN_PROGRESS {
        return None;
    }
    for player in players {
        credit(player, 16166);
    }
    // ScriptedInstance::DoRespawnGameObject defaults to one minute.
    Some((181074, 60))
}

pub(crate) fn grimstone_arrived(ctx: &ReducerContext, actor: &WorldEntity, point: u32) {
    if actor.map_id != MAP || actor.entry != 10096 || actor.instance_id == 0 || point != 5 {
        return;
    }
    let instance = actor.instance_id;
    upsert_state_row(ctx, instance, BRD, ENCOUNTER_DONE, 0);
    let challenge = get_encounter_state(ctx, instance, THELDREN);
    let Some((entry, seconds)) = arena_rewards(
        point,
        challenge,
        crate::instance::players_in(ctx, MAP, instance),
        |player, id| crate::quest::on_creature_killed(ctx, player, id),
    ) else {
        return;
    };
    upsert_state_row(ctx, instance, THELDREN, ENCOUNTER_DONE, 0);
    for spoils in ctx
        .db
        .game_gameobject()
        .by_template_scope()
        .filter((entry, MAP, instance))
        .filter(|go| go.despawned)
    {
        let spawn = crate::gameobject::spawn_guid_of(ctx, &spoils);
        let _ = crate::gameobject::summon_from_relay(ctx, (MAP, instance), spawn, seconds);
    }
}

#[test]
fn grimstone_rewards_every_present_player_once_at_the_last_waypoint() {
    let mut credit = Vec::new();
    for (point, state) in [
        (4, ENCOUNTER_IN_PROGRESS),
        (5, ENCOUNTER_NOT_STARTED),
        (5, ENCOUNTER_DONE),
    ] {
        assert_eq!(
            arena_rewards(point, state, [7, 11], |_, _| unreachable!()),
            None
        );
    }
    assert_eq!(
        arena_rewards(5, ENCOUNTER_IN_PROGRESS, [7, 11], |player, id| credit
            .push((player, id))),
        Some((181074, 60))
    );
    assert_eq!(credit, [(7, 16166), (11, 16166)]);
}

#[cfg(test)]
mod tests {
    use super::*;
    use EncounterSignal::*;

    #[test]
    fn vault_roll_pairs_each_keeper_once_and_never_rerolls() {
        for (i, entry) in [9437, 9438, 9439, 9441, 9442, 9443].into_iter().enumerate() {
            let roll = i as u32;
            let (keeper, portrait, _) = dark_keeper(ENCOUNTER_NOT_STARTED, roll).unwrap();
            assert_eq!((keeper, portrait), (entry, 164820 + roll));
            assert_eq!(dark_keeper(ENCOUNTER_DONE, roll), None);
        }
    }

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
