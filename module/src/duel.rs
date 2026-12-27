use spacetimedb::{reducer, table, ReducerContext, ScheduleAt, Table, TimeDuration};

use crate::gameobject::script::game_script_object_client;
use crate::spell::{CastGateRefusal, CastRefusalReason};
use crate::{game_character_contact, game_spell, game_world_entity, WorldEntity};

// DBCEnums.h AREA_FLAG_DUEL.
const AREA_FLAG_DUEL: u32 = 0x0000_0040;

pub(crate) mod state {
    pub const REQUESTED: u8 = 0;
    pub const COUNTDOWN: u8 = 1;
    pub const ACTIVE: u8 = 2;
}

pub(crate) mod event_kind {
    pub const REQUESTED: u8 = 0;
    pub const COUNTDOWN: u8 = 1;
    pub const ACTIVE: u8 = 2;
    pub const COMPLETE: u8 = 3;
    pub const OUT_OF_BOUNDS: u8 = 4;
    pub const IN_BOUNDS: u8 = 5;
}

pub(crate) mod completion_kind {
    pub const INTERRUPTED: u8 = 0;
    pub const WON: u8 = 2;
    pub const FLED: u8 = 3;
}

pub(crate) const COUNTDOWN_MICROS: i64 = 3_000_000;
pub(crate) const DUEL_TICK_MICROS: i64 = 250_000;
const FLAG_RADIUS_YARDS: f32 = 0.389; // GameObject::GetObjectBoundingRadius
pub(crate) const FLEE_GRACE_MICROS: i64 = 10_000_000;
pub(crate) const REQUEST_TIMEOUT_MICROS: i64 = 60_000_000;

#[table(
    accessor = game_duel,
    index(accessor = by_initiator, btree(columns = [initiator_guid])),
    index(accessor = by_challenged, btree(columns = [challenged_guid])),
    index(accessor = by_flag, btree(columns = [flag_guid]))
)]
pub struct Duel {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub flag_guid: u64,
    pub flag_entry: u32,
    pub initiator_guid: u64,
    pub challenged_guid: u64,
    pub map_id: u32,
    pub instance_id: u64,
    pub flag_x: f32,
    pub flag_y: f32,
    pub flag_z: f32,
    pub flag_orientation: f32,
    pub state: u8,
    // Unix microseconds; the countdown's end, which is the Duel's start once it is active.
    pub countdown_deadline_micros: i64,
    pub initiator_out_of_bounds_deadline_micros: i64,
    pub challenged_out_of_bounds_deadline_micros: i64,
    pub created_at_micros: i64,
    // Transport entries identify boats here. Zero denotes a stationary flag.
    #[default(0u32)]
    pub transport_entry: u32,
}

impl Duel {
    pub(crate) fn client_flag_guid(&self, ctx: &ReducerContext) -> u64 {
        ctx.db
            .game_script_object_client()
            .go_guid()
            .find(self.flag_guid)
            .map_or(self.flag_guid, |row| row.client_id)
    }
}

pub struct DuelEvent {
    pub recipient_guid: u64,
    pub kind: u8,
    pub completion_kind: u8,
    pub duel_id: u64,
    pub flag_guid: u64,
    pub initiator_guid: u64,
    pub challenged_guid: u64,
    pub winner_guid: u64,
    pub loser_guid: u64,
    pub winner_name: String,
    pub loser_name: String,
}

#[table(accessor = game_duel_schedule, scheduled(tick_duels))]
pub struct DuelSchedule {
    #[primary_key]
    #[auto_inc]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
}

/// Starts the Duel tick; `tick_duels` stops it once no Duel is left.
pub(crate) fn arm_tick(ctx: &ReducerContext) {
    let schedules = ctx.db.game_duel_schedule();
    if schedules.count() == 0 {
        schedules.insert(DuelSchedule {
            scheduled_id: 0,
            scheduled_at: crate::time::schedule_interval(
                ctx,
                TimeDuration::from_micros(DUEL_TICK_MICROS),
            ),
        });
    }
}

crate::character_owned!(delete, fn sweep_delete_game_duel(ctx, character_guid) {
    interrupt_duel_for(ctx, character_guid);
});
crate::character_owned!(not_transported, fn sweep_transfer_game_duel());

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RequestDenied {
    MissingPlayer,
    Dead,
    SelfTarget,
    DifferentPartition,
    CrossFaction,
    TargetBusy,
    DifferentTransport,
    Ignored,
    NoDuelingHere,
}

impl RequestDenied {
    /// The cast result vmangos `Spell::CheckCast` or `EffectDuel` reports; None drops silently.
    fn cast_refusal(self) -> Option<CastRefusalReason> {
        match self {
            Self::MissingPlayer => Some(CastRefusalReason::BadTargets),
            Self::DifferentTransport => Some(CastRefusalReason::NotOnTransport),
            Self::TargetBusy => Some(CastRefusalReason::TargetDueling),
            Self::NoDuelingHere => Some(CastRefusalReason::NoDueling),
            Self::Dead
            | Self::SelfTarget
            | Self::DifferentPartition
            | Self::CrossFaction
            | Self::Ignored => None,
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct RequestParticipant {
    guid: u64,
    is_player: bool,
    dead: bool,
    map_id: u32,
    instance_id: u64,
    race: u8,
    transport_entry: u32,
    may_duel_here: bool,
}

impl RequestParticipant {
    fn of(ctx: &ReducerContext, entity: &crate::WorldEntity) -> Self {
        Self {
            guid: entity.guid,
            is_player: entity.is_player(),
            dead: entity.dead || entity.health == 0,
            map_id: entity.map_id,
            instance_id: entity.instance_id,
            race: entity.race(),
            transport_entry: transport_entry(ctx, entity.guid),
            may_duel_here: may_duel_at(ctx, entity),
        }
    }
}

/// vmangos `Spell::EffectDuel`: only an area with `AREA_FLAG_DUEL` allows a Duel, and capitals and
/// dungeons lack it. vmangos allows a position with no area; LyraCore refuses one on an instanced
/// map, whose terrain may be missing.
fn may_duel_at(ctx: &ReducerContext, entity: &crate::WorldEntity) -> bool {
    let at = crate::world::position(ctx, entity);
    match crate::terrain::area_at_height(ctx, entity.map_id, at.x, at.y, at.z) {
        Some(area) => area.flags & AREA_FLAG_DUEL != 0,
        None => !lyracore_shared::instance::has_instance_population(entity.map_id),
    }
}

fn transport_entry(ctx: &ReducerContext, guid: u64) -> u32 {
    crate::transport::passenger(ctx, guid).map_or(0, |passenger| passenger.transport_entry)
}

/// CheckCast checks the target, transport and existing Duel before EffectDuel checks the area.
pub(crate) fn request_verdict(
    initiator: Option<RequestParticipant>,
    challenged: Option<RequestParticipant>,
    challenged_busy: bool,
    challenged_ignores_initiator: bool,
) -> Result<(), RequestDenied> {
    let (Some(initiator), Some(challenged)) = (initiator, challenged) else {
        return Err(RequestDenied::MissingPlayer);
    };
    if !initiator.is_player || !challenged.is_player {
        return Err(RequestDenied::MissingPlayer);
    }
    if initiator.dead || challenged.dead {
        return Err(RequestDenied::Dead);
    }
    if initiator.guid == challenged.guid {
        return Err(RequestDenied::SelfTarget);
    }
    if initiator.map_id != challenged.map_id || initiator.instance_id != challenged.instance_id {
        return Err(RequestDenied::DifferentPartition);
    }
    if !lyracore_shared::faction::same_team(initiator.race, challenged.race) {
        return Err(RequestDenied::CrossFaction);
    }
    if initiator.transport_entry != challenged.transport_entry {
        return Err(RequestDenied::DifferentTransport);
    }
    if challenged_busy {
        return Err(RequestDenied::TargetBusy);
    }
    if challenged_ignores_initiator {
        return Err(RequestDenied::Ignored);
    }
    if !initiator.may_duel_here || !challenged.may_duel_here {
        return Err(RequestDenied::NoDuelingHere);
    }
    Ok(())
}

fn challenge_verdict(
    ctx: &ReducerContext,
    initiator: Option<&crate::WorldEntity>,
    challenged: Option<&crate::WorldEntity>,
) -> Result<(), RequestDenied> {
    let (initiator_guid, challenged_guid) = (
        initiator.map_or(0, |entity| entity.guid),
        challenged.map_or(0, |entity| entity.guid),
    );
    let challenged_ignores_initiator = ctx
        .db
        .game_character_contact()
        .by_owner()
        .filter(&challenged_guid)
        .any(|contact| contact.is_ignore && contact.target_guid == initiator_guid);
    request_verdict(
        initiator.map(|entity| RequestParticipant::of(ctx, entity)),
        challenged.map(|entity| RequestParticipant::of(ctx, entity)),
        duel_involving(ctx, challenged_guid).is_some(),
        challenged_ignores_initiator,
    )
}

/// Casts the Duel spell `spell_id` from `caster` at `challenged_guid`. A refused challenge reports
/// its cast result once the cast's own Gates pass, after vmangos's range and power checks.
pub(crate) fn cast_challenge(
    ctx: &ReducerContext,
    caster: crate::WorldEntity,
    spell_id: u32,
    challenged_guid: u64,
) -> Result<(), CastGateRefusal> {
    let refusal = challenge_refusal(ctx, caster.guid, challenged_guid);
    crate::spell::do_cast_spell(ctx, caster, spell_id, challenged_guid)?;
    refusal.map_or(Ok(()), Err)
}

fn challenge_refusal(
    ctx: &ReducerContext,
    initiator_guid: u64,
    challenged_guid: u64,
) -> Option<CastGateRefusal> {
    let entities = ctx.db.game_world_entity();
    let denied = challenge_verdict(
        ctx,
        entities.guid().find(initiator_guid).as_ref(),
        entities.guid().find(challenged_guid).as_ref(),
    )
    .err()?;
    let reason = denied.cast_refusal()?;
    Some(CastGateRefusal::other(
        reason,
        format!("Duel challenge to {challenged_guid} refused: {denied:?}"),
    ))
}

pub(crate) fn duel_involving(ctx: &ReducerContext, guid: u64) -> Option<Duel> {
    let duels = ctx.db.game_duel();
    duels
        .by_initiator()
        .filter(&guid)
        .next()
        .or_else(|| duels.by_challenged().filter(&guid).next())
}

pub(crate) fn active_opponents(ctx: &ReducerContext, attacker_guid: u64, target_guid: u64) -> bool {
    attacker_guid != target_guid
        && duel_involving(ctx, attacker_guid)
            .is_some_and(|duel| active_pair(&duel, attacker_guid, target_guid))
}

pub(crate) fn has_duels(ctx: &ReducerContext) -> bool {
    ctx.db.game_duel().count() != 0
}

pub(crate) fn opposing_units(
    ctx: &ReducerContext,
    attacker: &WorldEntity,
    target: &WorldEntity,
) -> bool {
    units_are_opponents(
        attacker,
        target,
        |unit| crate::pvp::affecting_character(ctx, unit).map(|character| character.guid),
        |by, of| active_opponents(ctx, by, of),
    )
}

fn units_are_opponents(
    attacker: &WorldEntity,
    target: &WorldEntity,
    controller: impl Fn(&WorldEntity) -> Option<u64>,
    active_opponents: impl FnOnce(u64, u64) -> bool,
) -> bool {
    let Some(by) = controller(attacker) else {
        return false;
    };
    controller(target).is_some_and(|of| active_opponents(by, of))
}

/// The started Duel `guid` fights; vmangos `m_duel->startTime != 0`.
pub(crate) fn active_duel_of(ctx: &ReducerContext, guid: u64) -> Option<Duel> {
    duel_involving(ctx, guid).filter(|duel| duel.state == state::ACTIVE)
}

pub(crate) fn in_active_duel(ctx: &ReducerContext, guid: u64) -> bool {
    active_duel_of(ctx, guid).is_some()
}

/// The other duelist of `duel`, given one of its two.
pub(crate) fn opponent_in(duel: &Duel, guid: u64) -> u64 {
    if duel.initiator_guid == guid {
        duel.challenged_guid
    } else {
        duel.initiator_guid
    }
}

fn active_pair(duel: &Duel, attacker_guid: u64, target_guid: u64) -> bool {
    duel.state == state::ACTIVE
        && attacker_guid != target_guid
        && ((duel.initiator_guid == attacker_guid && duel.challenged_guid == target_guid)
            || (duel.challenged_guid == attacker_guid && duel.initiator_guid == target_guid))
}

fn duel_flag_guid(initiator_guid: u64, duel_id: u64) -> Option<u64> {
    use crate::gameobject::{banded_object_guid, DUEL_FLAG_BAND};
    banded_object_guid(DUEL_FLAG_BAND, initiator_guid, duel_id)
}

fn push_event(
    ctx: &ReducerContext,
    duel: &Duel,
    recipient_guid: u64,
    kind: u8,
    completion_kind: u8,
    winner_guid: u64,
    loser_guid: u64,
) {
    let event = DuelEvent {
        recipient_guid,
        kind,
        completion_kind,
        duel_id: duel.id,
        flag_guid: duel.client_flag_guid(ctx),
        initiator_guid: duel.initiator_guid,
        challenged_guid: duel.challenged_guid,
        winner_guid,
        loser_guid,
        winner_name: crate::helpers::character_by_guid(ctx, winner_guid)
            .map(|character| character.name)
            .unwrap_or_default(),
        loser_name: crate::helpers::character_by_guid(ctx, loser_guid)
            .map(|character| character.name)
            .unwrap_or_default(),
    };
    crate::native::duel::event(ctx, &event, duel);
}

fn push_both(ctx: &ReducerContext, duel: &Duel, kind: u8) {
    push_event(ctx, duel, duel.initiator_guid, kind, 0, 0, 0);
    push_event(ctx, duel, duel.challenged_guid, kind, 0, 0, 0);
}

pub(crate) fn request_duel(
    ctx: &ReducerContext,
    initiator_guid: u64,
    challenged_guid: u64,
    flag_entry: u32,
) {
    let entities = ctx.db.game_world_entity();
    let initiator = entities.guid().find(initiator_guid);
    let challenged = entities.guid().find(challenged_guid);
    let verdict = challenge_verdict(ctx, initiator.as_ref(), challenged.as_ref());
    // EffectDuel replaces the caster's previous Duel after CheckCast, before social and area checks.
    if !matches!(
        verdict,
        Ok(()) | Err(RequestDenied::Ignored | RequestDenied::NoDuelingHere)
    ) {
        return;
    }
    if let Some(previous) = duel_involving(ctx, initiator_guid) {
        let (kind, winner, loser) = cancellation_result(&previous, initiator_guid);
        // EffectDuel calls DuelComplete directly, without the /forfeit Beg cast.
        complete_duel(ctx, previous.id, kind, winner, loser);
    }
    if verdict.is_err() {
        return;
    }
    let initiator = initiator.expect("request verdict resolved initiator");
    let challenged = challenged.expect("request verdict resolved challenged character");
    let (initiator_at, challenged_at) = (
        crate::world::position(ctx, &initiator),
        crate::world::position(ctx, &challenged),
    );
    let inserted = ctx.db.game_duel().insert(Duel {
        id: 0,
        flag_guid: 0,
        flag_entry,
        initiator_guid,
        challenged_guid,
        map_id: initiator.map_id,
        instance_id: initiator.instance_id,
        flag_x: (initiator_at.x + challenged_at.x) * 0.5,
        flag_y: (initiator_at.y + challenged_at.y) * 0.5,
        flag_z: initiator_at.z,
        flag_orientation: initiator_at.orientation,
        state: state::REQUESTED,
        countdown_deadline_micros: 0,
        initiator_out_of_bounds_deadline_micros: 0,
        challenged_out_of_bounds_deadline_micros: 0,
        transport_entry: transport_entry(ctx, initiator_guid),
        created_at_micros: crate::time::now(ctx).to_micros_since_unix_epoch(),
    });
    let mut duel = inserted;
    let Some(flag_guid) = duel_flag_guid(duel.initiator_guid, duel.id) else {
        ctx.db.game_duel().id().delete(duel.id);
        return;
    };
    // The shard-wide identity stays private. All flag and arbiter packets use the same client id.
    if crate::gameobject::script::reserve_client_id(ctx, flag_guid, flag_entry, duel.id).is_none() {
        ctx.db.game_duel().id().delete(duel.id);
        return;
    }
    duel.flag_guid = flag_guid;
    let duel = ctx.db.game_duel().id().update(duel);
    arm_tick(ctx);
    // Flags bypass AOI grants. Only the two participants receive the initial CREATE.
    #[cfg(feature = "conformance_test_fixture")]
    crate::native::debug::record_birth_for(
        ctx,
        duel.flag_guid,
        vec![duel.initiator_guid, duel.challenged_guid],
    );
    push_both(ctx, &duel, event_kind::REQUESTED);
}

fn begin_countdown(duel: &mut Duel, actor_guid: u64, now_micros: i64) -> bool {
    if actor_guid != duel.challenged_guid
        || !matches!(duel.state, state::REQUESTED | state::COUNTDOWN)
    {
        return false;
    }
    // vmangos records the whole second of the most recent acceptance until combat starts.
    duel.state = state::COUNTDOWN;
    duel.countdown_deadline_micros =
        now_micros - now_micros.rem_euclid(1_000_000) + COUNTDOWN_MICROS;
    true
}

// Both replies address the sender's current Duel, regardless of the GUID on the wire.
pub(crate) fn accept_duel(ctx: &ReducerContext, actor_guid: u64, _flag_guid: u64) {
    let Some(mut duel) = duel_involving(ctx, actor_guid) else {
        return;
    };
    let now = crate::time::now(ctx).to_micros_since_unix_epoch();
    if !begin_countdown(&mut duel, actor_guid, now) {
        return;
    }
    let duel = ctx.db.game_duel().id().update(duel);
    push_both(ctx, &duel, event_kind::COUNTDOWN);
}

pub(crate) fn countdown_due(state: u8, deadline_micros: i64, now_micros: i64) -> bool {
    state == state::COUNTDOWN && now_micros >= deadline_micros
}

fn request_expired(state: u8, created_at_micros: i64, now_micros: i64) -> bool {
    state == state::REQUESTED
        && now_micros.saturating_sub(created_at_micros) >= REQUEST_TIMEOUT_MICROS
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BoundaryTransition {
    None,
    OutOfBounds { deadline_micros: i64 },
    InBounds,
    Fled,
}

fn boundary_transition(outside: bool, deadline_micros: i64, now_micros: i64) -> BoundaryTransition {
    if !outside {
        return if deadline_micros == 0 {
            BoundaryTransition::None
        } else {
            BoundaryTransition::InBounds
        };
    }
    if deadline_micros == 0 {
        BoundaryTransition::OutOfBounds {
            deadline_micros: now_micros - now_micros.rem_euclid(1_000_000) + FLEE_GRACE_MICROS,
        }
    } else if now_micros >= deadline_micros {
        BoundaryTransition::Fled
    } else {
        BoundaryTransition::None
    }
}

fn check_boundary(
    ctx: &ReducerContext,
    duel: Duel,
    entity: &crate::WorldEntity,
    now: i64,
) -> Option<Duel> {
    let deadline = if entity.guid == duel.initiator_guid {
        duel.initiator_out_of_bounds_deadline_micros
    } else {
        duel.challenged_out_of_bounds_deadline_micros
    };
    let outside = if duel.transport_entry != 0 {
        transport_entry(ctx, entity.guid) != duel.transport_entry
    } else {
        let at = crate::world::position(ctx, entity);
        let radius = crate::combat::reach::bounding_radius(ctx, entity);
        outside_duel_boundary_at(&duel, at.x, at.y, at.z, radius, deadline != 0)
    };
    apply_boundary_transition(
        ctx,
        duel,
        entity.guid,
        boundary_transition(outside, deadline, now),
    )
}

fn outside_duel_boundary_at(
    duel: &Duel,
    x: f32,
    y: f32,
    z: f32,
    radius: f32,
    warned: bool,
) -> bool {
    let dx = x - duel.flag_x;
    let dy = y - duel.flag_y;
    let dz = z - duel.flag_z;
    // Player::CheckDuelDistance uses IsWithinDist's strict comparison and both bounding radii.
    let limit = if warned { 70.0 } else { 75.0 };
    let distance = limit + (radius + FLAG_RADIUS_YARDS);
    dx * dx + dy * dy + dz * dz >= distance * distance
}

fn is_live_duel_participant(duel: &Duel, entity: Option<&crate::WorldEntity>) -> bool {
    let Some(entity) = entity else {
        return false;
    };
    live_duel_participant_verdict(
        duel,
        entity.is_player(),
        entity.dead,
        entity.health,
        entity.map_id,
        entity.instance_id,
    )
}

fn live_duel_participant_verdict(
    duel: &Duel,
    is_player: bool,
    dead: bool,
    health: u32,
    map_id: u32,
    instance_id: u64,
) -> bool {
    is_player && !dead && health > 0 && map_id == duel.map_id && instance_id == duel.instance_id
}

fn apply_boundary_transition(
    ctx: &ReducerContext,
    mut duel: Duel,
    participant_guid: u64,
    transition: BoundaryTransition,
) -> Option<Duel> {
    match transition {
        BoundaryTransition::None => Some(duel),
        BoundaryTransition::OutOfBounds { deadline_micros } => {
            if participant_guid == duel.initiator_guid {
                duel.initiator_out_of_bounds_deadline_micros = deadline_micros;
            } else {
                duel.challenged_out_of_bounds_deadline_micros = deadline_micros;
            }
            let duel = ctx.db.game_duel().id().update(duel);
            push_event(
                ctx,
                &duel,
                participant_guid,
                event_kind::OUT_OF_BOUNDS,
                0,
                0,
                0,
            );
            Some(duel)
        }
        BoundaryTransition::InBounds => {
            if participant_guid == duel.initiator_guid {
                duel.initiator_out_of_bounds_deadline_micros = 0;
            } else {
                duel.challenged_out_of_bounds_deadline_micros = 0;
            }
            let duel = ctx.db.game_duel().id().update(duel);
            push_event(ctx, &duel, participant_guid, event_kind::IN_BOUNDS, 0, 0, 0);
            Some(duel)
        }
        BoundaryTransition::Fled => {
            let winner_guid = opponent_in(&duel, participant_guid);
            end_duel_fight(
                ctx,
                duel.id,
                completion_kind::FLED,
                winner_guid,
                participant_guid,
            );
            None
        }
    }
}

/// vmangos casts Beg on the loser of a Duel that a hit or a forfeit decides.
pub(crate) const BEG_SPELL: u32 = 7267;

/// vmangos `CombatStopWithPets(true)` for both duelists, then `Player::DuelComplete`: how a hit, a
/// death, a forfeit or fleeing the boundary ends a Duel. The loser of a `WON` Duel casts Beg first.
pub(crate) fn end_duel_fight(
    ctx: &ReducerContext,
    duel_id: u64,
    kind: u8,
    winner_guid: u64,
    loser_guid: u64,
) {
    let Some(duel) = ctx.db.game_duel().id().find(duel_id) else {
        return;
    };
    crate::combat::stop_combat_with_pets(ctx, duel.initiator_guid);
    crate::combat::stop_combat_with_pets(ctx, duel.challenged_guid);
    if kind == completion_kind::WON {
        beg(ctx, loser_guid);
    }
    complete_duel(ctx, duel_id, kind, winner_guid, loser_guid);
}

fn beg(ctx: &ReducerContext, loser_guid: u64) {
    let Some(loser) = ctx.db.game_world_entity().guid().find(loser_guid) else {
        return;
    };
    if let Err(reason) =
        crate::spell::cast_triggered(ctx, loser_guid, BEG_SPELL, loser.level as u8, loser_guid)
    {
        spacetimedb::log::info!("Duel loser {loser_guid} did not cast Beg: {reason}");
    }
}

/// vmangos `Unit::DealDamage`: a duelist's death stops both duelists' combat and ends the Duel.
pub(crate) fn interrupt_duel_on_death(ctx: &ReducerContext, victim_guid: u64) {
    if let Some(duel) = duel_involving(ctx, victim_guid) {
        end_duel_fight(ctx, duel.id, completion_kind::INTERRUPTED, 0, 0);
    }
}

fn complete_duel(
    ctx: &ReducerContext,
    duel_id: u64,
    completion_kind: u8,
    winner_guid: u64,
    loser_guid: u64,
) {
    let duels = ctx.db.game_duel();
    let Some(duel) = duels.id().find(duel_id) else {
        return;
    };
    duels.id().delete(duel_id);
    let active = duel.state == state::ACTIVE;
    let first = duel_side(ctx, duel.initiator_guid, duel.challenged_guid, active);
    let second = duel_side(ctx, duel.challenged_guid, duel.initiator_guid, active);
    if active {
        traps_seen_anew(ctx, &duel);
        for (character, opponents) in [
            (duel.initiator_guid, &second),
            (duel.challenged_guid, &first),
        ] {
            if opponents.contains(&crate::creatures::pet::orders(ctx, character).2) {
                crate::creatures::pet::cancel_attack_order(ctx, character);
            }
        }
    }
    crate::combat::stop_duel_combat(ctx, &first, &second);
    if completion_kind != completion_kind::INTERRUPTED {
        crate::combat::drop_extra_attacks(ctx, duel.initiator_guid);
        crate::combat::drop_extra_attacks(ctx, duel.challenged_guid);
    }
    remove_duel_auras(ctx, &duel, &first, &second);
    crate::combo::forget_side(ctx, duel.initiator_guid, duel.challenged_guid);
    crate::combo::forget_side(ctx, duel.challenged_guid, duel.initiator_guid);
    push_event(
        ctx,
        &duel,
        duel.initiator_guid,
        event_kind::COMPLETE,
        completion_kind,
        winner_guid,
        loser_guid,
    );
    push_event(
        ctx,
        &duel,
        duel.challenged_guid,
        event_kind::COMPLETE,
        completion_kind,
        winner_guid,
        loser_guid,
    );
    ctx.db
        .game_script_object_client()
        .go_guid()
        .delete(duel.flag_guid);
}

fn duel_side(ctx: &ReducerContext, character: u64, opponent: u64, active: bool) -> Vec<u64> {
    let mut side = vec![character];
    if active {
        side.extend(
            ctx.db
                .game_world_entity()
                .by_owner_guid()
                .filter(character)
                .filter(|unit| !unit.is_player())
                .map(|unit| unit.guid),
        );
        if let Some(charm) = crate::spell::charm::charm_of(ctx, character).filter(|charm| {
            lyracore_shared::guid::high(charm.charmed_guid) == 0 && charm.charmed_guid != opponent
        }) {
            side.push(charm.charmed_guid);
        }
    }
    side
}

/// A Duel that starts or ends changes how its duelists see each other's placed traps.
fn traps_seen_anew(ctx: &ReducerContext, duel: &Duel) {
    for guid in [duel.initiator_guid, duel.challenged_guid] {
        crate::hunter_trap::reaction_changed(ctx, guid);
    }
}

fn remove_duel_auras(ctx: &ReducerContext, duel: &Duel, first: &[u64], second: &[u64]) {
    let Some(started_at_micros) = started_at_micros(duel) else {
        return;
    };
    let active_charm = |character| {
        let charm = crate::spell::charm::charm_of(ctx, character)?;
        if charm.holds_own_pet() {
            return None;
        }
        let aura = crate::spell::charm::holding_aura(ctx, &charm);
        Some((charm, aura))
    };
    let first_charm = active_charm(duel.initiator_guid);
    let second_charm = active_charm(duel.challenged_guid);
    let spells = ctx.db.game_spell();
    let mut doomed = Vec::new();
    for (side, charm, opponents, enemy_charm, enemy) in [
        (
            first,
            &first_charm,
            second,
            &second_charm,
            duel.challenged_guid,
        ),
        (
            second,
            &second_charm,
            first,
            &first_charm,
            duel.initiator_guid,
        ),
    ] {
        if let Some((charm, Some(aura))) = charm {
            if charm.summoner_guid == enemy
                && aura.applied_at.to_micros_since_unix_epoch() >= started_at_micros
            {
                doomed.push(aura.clone());
            }
        }
        for &target in side {
            doomed.extend(crate::spell::auras_on(ctx, target).filter(|aura| {
                opponents.contains(&aura.caster_guid)
                    && aura.applied_at.to_micros_since_unix_epoch() >= started_at_micros
                    && after_duel_charm(charm.as_ref(), target, aura)
                    && after_duel_charm(enemy_charm.as_ref(), aura.caster_guid, aura)
                    && spells
                        .spell_id()
                        .find(aura.spell_id)
                        .is_some_and(|spell| spell.negative())
            }));
        }
    }
    crate::spell::shed_auras(ctx, doomed);
}

// Aura rows carry no controller history. The current charm bounds known control of its target.
fn after_duel_charm(
    charm: Option<&(crate::spell::charm::Charm, Option<crate::Aura>)>,
    unit: u64,
    aura: &crate::Aura,
) -> bool {
    charm.is_none_or(|(charm, holding)| {
        charm.charmed_guid != unit
            || holding.as_ref().is_some_and(|holding| {
                (aura.applied_at, aura.id) >= (holding.applied_at, holding.id)
            })
    })
}

fn started_at_micros(duel: &Duel) -> Option<i64> {
    (duel.state == state::ACTIVE).then_some(duel.countdown_deadline_micros)
}

/// vmangos `Player::TeleportTo` and `SwitchInstance`: leaving the Duel's map or Instance flees it.
pub(crate) fn flee_by_teleport(ctx: &ReducerContext, character_guid: u64) {
    let Some(duel) = duel_involving(ctx, character_guid) else {
        return;
    };
    if duel.state == state::REQUESTED {
        complete_duel(ctx, duel.id, completion_kind::INTERRUPTED, 0, 0);
    } else {
        let winner_guid = opponent_in(&duel, character_guid);
        complete_duel(
            ctx,
            duel.id,
            completion_kind::FLED,
            winner_guid,
            character_guid,
        );
    }
}

pub(crate) fn interrupt_duel_for(ctx: &ReducerContext, character_guid: u64) {
    if let Some(duel) = duel_involving(ctx, character_guid) {
        complete_duel(ctx, duel.id, completion_kind::INTERRUPTED, 0, 0);
    }
}

/// A restart ends every Duel without a winner, as the logout of a duelist does.
pub(crate) fn end_all(ctx: &ReducerContext) {
    for duel in ctx.db.game_duel().iter().collect::<Vec<_>>() {
        complete_duel(ctx, duel.id, completion_kind::INTERRUPTED, 0, 0);
    }
}

/// vmangos `HandleDuelCancelledOpcode`: a forfeit after the countdown gives the opponent the win.
fn cancellation_result(duel: &Duel, actor_guid: u64) -> (u8, u64, u64) {
    if duel.state != state::ACTIVE {
        return (completion_kind::INTERRUPTED, 0, 0);
    }
    (
        completion_kind::WON,
        opponent_in(duel, actor_guid),
        actor_guid,
    )
}

pub(crate) fn cancel_duel(ctx: &ReducerContext, actor_guid: u64, _flag_guid: u64) {
    let Some(duel) = duel_involving(ctx, actor_guid) else {
        return;
    };
    let (kind, winner, loser) = cancellation_result(&duel, actor_guid);
    if kind == completion_kind::WON {
        end_duel_fight(ctx, duel.id, kind, winner, loser);
    } else {
        complete_duel(ctx, duel.id, kind, winner, loser);
    }
}

#[reducer]
pub fn tick_duels(ctx: &ReducerContext, schedule: DuelSchedule) {
    if !crate::time::scheduler_authorized(ctx) {
        return;
    }
    let now = crate::time::now(ctx).to_micros_since_unix_epoch();
    let live_duels: Vec<Duel> = ctx.db.game_duel().iter().collect();
    let entities = ctx.db.game_world_entity();
    for mut duel in live_duels {
        let initiator = entities.guid().find(duel.initiator_guid);
        let challenged = entities.guid().find(duel.challenged_guid);
        if !is_live_duel_participant(&duel, initiator.as_ref())
            || !is_live_duel_participant(&duel, challenged.as_ref())
        {
            complete_duel(ctx, duel.id, completion_kind::INTERRUPTED, 0, 0);
            continue;
        }
        if request_expired(duel.state, duel.created_at_micros, now) {
            complete_duel(ctx, duel.id, completion_kind::INTERRUPTED, 0, 0);
            continue;
        }

        if countdown_due(duel.state, duel.countdown_deadline_micros, now) {
            duel.state = state::ACTIVE;
            duel = ctx.db.game_duel().id().update(duel);
            push_both(ctx, &duel, event_kind::ACTIVE);
            traps_seen_anew(ctx, &duel);
        }
        // CheckDuelDistance applies from the request onward, including during the countdown.
        let Some(duel) = check_boundary(
            ctx,
            duel,
            initiator.as_ref().expect("participant checked above"),
            now,
        ) else {
            continue;
        };
        let _ = check_boundary(
            ctx,
            duel,
            challenged.as_ref().expect("participant checked above"),
            now,
        );
    }
    if !has_duels(ctx) {
        ctx.db
            .game_duel_schedule()
            .scheduled_id()
            .delete(schedule.scheduled_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entity(guid: u64, map_id: u32, instance_id: u64) -> RequestParticipant {
        RequestParticipant {
            guid,
            is_player: true,
            dead: false,
            map_id,
            instance_id,
            race: 1,
            transport_entry: 0,
            may_duel_here: true,
        }
    }

    fn duel() -> Duel {
        Duel {
            id: 7,
            flag_guid: 99,
            flag_entry: 21_680,
            initiator_guid: 1,
            challenged_guid: 2,
            map_id: 0,
            instance_id: 0,
            flag_x: 1.0,
            flag_y: 2.0,
            flag_z: 3.0,
            flag_orientation: 0.5,
            state: state::REQUESTED,
            countdown_deadline_micros: 0,
            initiator_out_of_bounds_deadline_micros: 0,
            challenged_out_of_bounds_deadline_micros: 0,
            created_at_micros: 0,
            transport_entry: 0,
        }
    }

    #[test]
    fn request_gate_accepts_two_live_players_in_one_partition() {
        let a = entity(1, 0, 4);
        let b = entity(2, 0, 4);
        assert_eq!(request_verdict(Some(a), Some(b), false, false), Ok(()));
    }

    #[test]
    fn request_gate_rejects_invalid_dead_self_cross_partition_and_busy() {
        let a = entity(1, 0, 4);
        let mut b = entity(2, 0, 4);
        assert_eq!(
            request_verdict(Some(a), None, false, false),
            Err(RequestDenied::MissingPlayer)
        );
        b.dead = true;
        assert_eq!(
            request_verdict(Some(a), Some(b), false, false),
            Err(RequestDenied::Dead)
        );
        let same = entity(1, 0, 4);
        assert_eq!(
            request_verdict(Some(a), Some(same), false, false),
            Err(RequestDenied::SelfTarget)
        );
        let elsewhere = entity(2, 1, 4);
        assert_eq!(
            request_verdict(Some(a), Some(elsewhere), false, false),
            Err(RequestDenied::DifferentPartition)
        );
        let b = entity(2, 0, 4);
        assert_eq!(
            request_verdict(Some(a), Some(b), true, false),
            Err(RequestDenied::TargetBusy)
        );
    }

    #[test]
    fn a_challenge_requires_the_same_transport_before_checking_the_target_duel() {
        let mut a = entity(1, 0, 4);
        let mut b = entity(2, 0, 4);
        a.transport_entry = 10;
        for entry in [0, 11] {
            b.transport_entry = entry;
            assert_eq!(
                request_verdict(Some(a), Some(b), true, false),
                Err(RequestDenied::DifferentTransport)
            );
        }
        b.transport_entry = 10;
        assert_eq!(request_verdict(Some(a), Some(b), false, false), Ok(()));
    }

    #[test]
    fn a_challenge_refuses_in_vmangos_check_cast_then_effect_duel_order() {
        let a = entity(1, 0, 4);
        let b = entity(2, 0, 4);
        assert_eq!(
            request_verdict(Some(a), Some(b), true, true),
            Err(RequestDenied::TargetBusy)
        );
        assert_eq!(
            request_verdict(Some(a), Some(b), false, true),
            Err(RequestDenied::Ignored)
        );
        let in_capital = |participant: RequestParticipant| RequestParticipant {
            may_duel_here: false,
            ..participant
        };
        assert_eq!(
            request_verdict(Some(a), Some(in_capital(b)), false, false),
            Err(RequestDenied::NoDuelingHere)
        );
        assert_eq!(
            request_verdict(Some(in_capital(a)), Some(b), false, false),
            Err(RequestDenied::NoDuelingHere)
        );
    }

    #[test]
    fn only_checks_with_a_vmangos_cast_result_report_one() {
        use CastRefusalReason as R;
        for (denied, reported) in [
            (RequestDenied::MissingPlayer, Some(R::BadTargets)),
            (RequestDenied::TargetBusy, Some(R::TargetDueling)),
            (RequestDenied::NoDuelingHere, Some(R::NoDueling)),
            (RequestDenied::DifferentTransport, Some(R::NotOnTransport)),
            (RequestDenied::Ignored, None),
            (RequestDenied::DifferentPartition, None),
        ] {
            assert_eq!(denied.cast_refusal(), reported, "{denied:?}");
        }
    }

    #[test]
    fn request_gate_rejects_cross_faction_pairs() {
        let a = entity(1, 0, 4);
        let mut b = entity(2, 0, 4);
        b.race = 2;
        assert_eq!(
            request_verdict(Some(a), Some(b), false, false),
            Err(RequestDenied::CrossFaction)
        );
    }

    #[test]
    fn only_the_challenged_character_can_start_or_restart_the_countdown() {
        let mut duel = duel();
        assert!(!begin_countdown(&mut duel, 1, 1_000_000));
        assert_eq!(duel.state, state::REQUESTED);
        assert!(begin_countdown(&mut duel, 2, 1_999_999));
        assert_eq!(duel.state, state::COUNTDOWN);
        assert_eq!(duel.countdown_deadline_micros, 4_000_000);

        assert!(!begin_countdown(&mut duel, 1, 2_000_000));
        assert_eq!(duel.countdown_deadline_micros, 4_000_000);
        assert!(begin_countdown(&mut duel, 2, 2_000_000));
        let deadline = duel.countdown_deadline_micros;
        assert_eq!(deadline, 5_000_000);
        assert!(!countdown_due(duel.state, deadline, 4_999_999));
        assert!(countdown_due(duel.state, deadline, 5_000_000));

        duel.state = state::ACTIVE;
        assert!(!begin_countdown(&mut duel, 2, 5_000_000));
        assert_eq!(duel.state, state::ACTIVE);
        assert_eq!(duel.countdown_deadline_micros, deadline);
    }

    #[test]
    fn pending_cancel_interrupts_while_active_cancel_yields_the_win_to_the_opponent() {
        let mut duel = duel();
        assert_eq!(
            cancellation_result(&duel, duel.challenged_guid),
            (completion_kind::INTERRUPTED, 0, 0)
        );
        duel.state = state::COUNTDOWN;
        assert_eq!(
            cancellation_result(&duel, duel.initiator_guid),
            (completion_kind::INTERRUPTED, 0, 0)
        );
        duel.state = state::ACTIVE;
        assert_eq!(
            cancellation_result(&duel, duel.challenged_guid),
            (
                completion_kind::WON,
                duel.initiator_guid,
                duel.challenged_guid
            )
        );
        assert_eq!(
            cancellation_result(&duel, duel.initiator_guid),
            (
                completion_kind::WON,
                duel.challenged_guid,
                duel.initiator_guid
            )
        );
    }

    #[test]
    fn only_an_active_duel_has_a_start_time() {
        let mut duel = duel();
        duel.countdown_deadline_micros = 5_000;
        for pending in [state::REQUESTED, state::COUNTDOWN] {
            duel.state = pending;
            assert_eq!(started_at_micros(&duel), None);
        }
        duel.state = state::ACTIVE;
        assert_eq!(started_at_micros(&duel), Some(5_000));
    }

    #[test]
    fn abandoned_request_expires_at_the_exact_timeout() {
        assert!(!request_expired(
            state::REQUESTED,
            1_000,
            1_000 + REQUEST_TIMEOUT_MICROS - 1
        ));
        assert!(request_expired(
            state::REQUESTED,
            1_000,
            1_000 + REQUEST_TIMEOUT_MICROS
        ));
        assert!(!request_expired(
            state::COUNTDOWN,
            1_000,
            1_000 + REQUEST_TIMEOUT_MICROS
        ));
    }

    #[test]
    fn only_active_participants_are_combat_opponents() {
        let mut duel = duel();
        assert!(!active_pair(&duel, 1, 2));
        duel.state = state::COUNTDOWN;
        assert!(!active_pair(&duel, 1, 2));
        duel.state = state::ACTIVE;
        assert!(active_pair(&duel, 1, 2));
        assert!(active_pair(&duel, 2, 1));
        assert!(!active_pair(&duel, 1, 3));
        assert!(!active_pair(&duel, 1, 1));
    }

    #[test]
    fn a_duel_makes_only_the_opposing_characters_and_their_units_hostile() {
        let mut duel = Duel {
            state: state::COUNTDOWN,
            ..duel()
        };
        let unit = |guid, owner_guid| WorldEntity {
            owner_guid,
            ..WorldEntity::blank(guid, 0, 0, [0.0; 4])
        };
        let first = unit(1, 0);
        let second = unit(2, 0);
        let pet = unit(10, first.guid);
        let other_pet = unit(20, second.guid);
        let other_totem = unit(21, second.guid);
        let outsider = unit(30, 3);
        let opponent = |a, b, duel: Option<&Duel>| {
            units_are_opponents(
                a,
                b,
                |unit| {
                    Some(if unit.owner_guid == 0 {
                        unit.guid
                    } else {
                        unit.owner_guid
                    })
                },
                |by, of| duel.is_some_and(|duel| active_pair(duel, by, of)),
            )
        };

        assert!(!opponent(&first, &other_pet, Some(&duel)));
        duel.state = state::ACTIVE;
        for (a, b) in [
            (&first, &other_pet),
            (&pet, &second),
            (&pet, &other_pet),
            (&pet, &other_totem),
        ] {
            assert!(opponent(a, b, Some(&duel)), "{} vs {}", a.guid, b.guid);
            assert!(opponent(b, a, Some(&duel)), "{} vs {}", b.guid, a.guid);
        }
        assert!(!opponent(&pet, &outsider, Some(&duel)));
        assert!(!opponent(&pet, &first, Some(&duel)));
        assert!(!opponent(&pet, &other_pet, None));
    }

    #[test]
    fn duel_boundary_uses_both_radii_and_a_shorter_return_distance() {
        let duel = duel();
        let outside = |distance: f32, warned| {
            outside_duel_boundary_at(&duel, 1.0, 2.0, 3.0 + distance, 0.611, warned)
        };
        assert!(!outside(75.999, false));
        assert!(outside(76.0, false));
        assert!(outside(71.0, true));
        assert!(!outside(70.999, true));
    }

    #[test]
    fn fleeing_uses_whole_seconds_from_the_first_warning() {
        assert_eq!(
            boundary_transition(true, 0, 1_000),
            BoundaryTransition::OutOfBounds {
                deadline_micros: FLEE_GRACE_MICROS
            }
        );
        assert_eq!(
            boundary_transition(true, 11_000, 10_999),
            BoundaryTransition::None
        );
        assert_eq!(
            boundary_transition(true, 11_000, 11_000),
            BoundaryTransition::Fled
        );
    }

    #[test]
    fn returning_clears_one_deadline_and_a_second_exit_starts_a_new_one() {
        assert_eq!(
            boundary_transition(false, 42, 100),
            BoundaryTransition::InBounds
        );
        assert_eq!(boundary_transition(false, 0, 100), BoundaryTransition::None);
        assert_eq!(
            boundary_transition(true, 0, 2_000_200),
            BoundaryTransition::OutOfBounds {
                deadline_micros: 2_000_000 + FLEE_GRACE_MICROS
            }
        );
    }

    #[test]
    fn only_live_participants_on_the_duel_partition_survive_reaping() {
        let duel = duel();
        assert!(live_duel_participant_verdict(&duel, true, false, 1, 0, 0));
        assert!(!live_duel_participant_verdict(&duel, true, true, 1, 0, 0));
        assert!(!live_duel_participant_verdict(&duel, true, false, 0, 0, 0));
        assert!(!live_duel_participant_verdict(&duel, true, false, 1, 0, 1));
        assert!(!live_duel_participant_verdict(&duel, false, false, 1, 0, 0));
    }

    #[test]
    fn flag_identity_is_unique_across_duels_and_shards_without_wrapping() {
        let first = duel_flag_guid(7, 1).unwrap();
        assert_eq!(first, duel_flag_guid(7, 1).unwrap());
        assert_ne!(first, duel_flag_guid(7, 2).unwrap());
        assert_ne!(first, duel_flag_guid(1_000_000_007, 1).unwrap());
        assert!(crate::gameobject::is_gameobject_guid(first));
        assert_ne!(
            duel_flag_guid(1_000_000_007, 99),
            duel_flag_guid(2_000_000_007, 99),
            "realm-wide character GUID ranges must produce distinct flag GUIDs across shards"
        );
        assert_eq!(duel_flag_guid(7, crate::auth::GUID_RANGE_SIZE), None);
    }
}
