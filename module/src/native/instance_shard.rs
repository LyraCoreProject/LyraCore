use lyracore_protocol::messages::vanilla::{opcodes::ServerOpcodeMessage, SMSG_NOTIFICATION};
use spacetimedb::{
    reducer, sats::bsatn, table, ConnectionId, Identity, ReducerContext, ScheduleAt, SpacetimeType,
    Table, TimeDuration,
};

use super::instance_allocation::{self, Displaced, PlacementChange};
use super::peer_call::{self, Answer, Outcome};
use super::{
    directory::{self, game_map_owner},
    instance_reset,
    realm_party::{self, PartyCharacter},
    transfer::Departure,
};
use crate::{
    game_area_trigger,
    group::game_group,
    instance::{self, game_instance, game_instance_binding},
    peer::{realm_shard, require_sender},
    remote_bindings::peer as remote,
};

const ADMISSION_MICROS: i64 = 60_000_000;

#[derive(SpacetimeType, Clone)]
pub struct Request {
    id: u64,
    actor: PartyCharacter,
    map: u32,
    binding: u64,
    trigger: u32,
    x: f32,
    y: f32,
    z: f32,
    o: f32,
    expires: i64,
}

#[derive(SpacetimeType)]
pub(super) struct Admission {
    request: Request,
    binding_world: Option<Identity>,
    /// The source's Group when it queued the entry, 0 for none. Every source sends `Some`.
    queued_group: Option<u64>,
}

#[derive(SpacetimeType)]
pub(super) struct AdmissionParty {
    group: u64,
    snapshot: Vec<u8>,
}

fn admission(bytes: &[u8]) -> Result<Admission, String> {
    peer_call::decode(bytes)
}

#[table(
    accessor = game_instance_entry,
    name = "volatile_game_instance_entry",
    scheduled(expire_instance_entry),
)]
pub struct InstanceEntry {
    #[primary_key]
    pub id: u64,
    pub scheduled_at: ScheduleAt,
    #[unique]
    pub guid: u64,
    pub request: Vec<u8>,
}
crate::virtual_clock_exempt!(game_instance_entry);

crate::character_owned!(delete, fn sweep_delete_game_instance_entry(ctx, character_guid) {
    ctx.db.game_instance_entry().guid().delete(character_guid);
});
// Admission requests settle on the source Shard before Transfer.
crate::character_owned!(not_transported, fn sweep_transfer_game_instance_entry());

/// Peer Call kind 11. Placement changes retry on non-delivery. For entry and reset a World
/// Session waits on each, and a deadline or the request's expiry settles what does not come back.
#[derive(SpacetimeType)]
pub(crate) enum Message {
    /// A Character's entry, from its World Shard to the Realm Shard.
    Entry(EntryCall),
    /// The Realm Shard admits the Character to the World Shard that hosts its Instance.
    Admit(AdmitCall),
    /// The admission's result, back to the Character's World Shard.
    Answer(AnswerCall),
    /// The Realm Shard asks one World Shard to reset its Instances.
    Reset(instance_reset::ResetCall),
    /// One World Shard's reset results, or `None` when it could not reset, to the actor's Shard.
    ResetResult(instance_reset::ResetResultCall),
    // Appended variants keep queued kind 11 calls readable across a publish.
    EntryAs(EntryAs),
    AdmitAs(AdmitAs),
    Placement(PlacementChange),
    Displaced(Displaced),
}

#[derive(SpacetimeType, Clone, Copy, Default)]
pub(crate) struct EntryFacts {
    gm: bool,
    /// The carried binding is permanent, so it precedes Group placement.
    locked: bool,
}

#[derive(SpacetimeType)]
pub(crate) struct EntryAs {
    call: EntryCall,
    facts: EntryFacts,
}

#[derive(SpacetimeType)]
pub(crate) struct AdmitAs {
    call: AdmitCall,
    facts: EntryFacts,
}

/// `request` holds the `Admission` bytes, which the source compares with its pending entry.
#[derive(SpacetimeType)]
pub(crate) struct EntryCall {
    pub request: Vec<u8>,
}

#[derive(SpacetimeType)]
pub(crate) struct AdmitCall {
    pub source: Identity,
    pub request: Vec<u8>,
    /// The `AdmissionParty` bytes: the Character's Group and a Group snapshot of up to a raid.
    pub party: Vec<u8>,
}

#[derive(SpacetimeType)]
pub(crate) struct AnswerCall {
    pub request: Vec<u8>,
    pub admitted: Admitted,
}

/// What became of an admission.
#[derive(SpacetimeType, Clone)]
pub(crate) enum Admitted {
    /// The Instance host holds a lease on this Instance for the Character.
    Instance(u64),
    /// The Realm Shard or the Instance host did not admit the entry, for this reason.
    Refused(String),
}

impl Admitted {
    // Peer calls carry the reducer refusal as text. Match only the
    // gameplay refusals and leave transport errors on the generic notice.
    fn entry_refusal(&self) -> Option<instance::EntryRefusal> {
        let Self::Refused(reason) = self else {
            return None;
        };
        [
            instance::EntryRefusal::Full,
            instance::EntryRefusal::TooManyInstances,
            instance::EntryRefusal::InCombat,
        ]
        .into_iter()
        .find(|refusal| refusal.to_string() == *reason)
    }

    fn refused(reason: &str) -> Self {
        Self::Refused(if reason.is_empty() {
            "Instance admission refused with no reason".into()
        } else {
            reason.into()
        })
    }

    // An answer from before Peer Calls refused with Instance 0 or a reason.
    fn before_calls(instance_id: u64, error: String) -> Self {
        if instance_id != 0 && error.is_empty() {
            Self::Instance(instance_id)
        } else {
            Self::refused(&error)
        }
    }
}

impl peer_call::Call for Message {
    const KIND: peer_call::CallKind = peer_call::CallKind::Instance;

    fn subject(&self) -> String {
        let entry = |request: &[u8]| {
            admission(request).map_or_else(
                |_| "unreadable Instance entry".to_string(),
                |admission| {
                    format!(
                        "Instance entry {} of Character {}",
                        admission.request.id, admission.request.actor.guid
                    )
                },
            )
        };
        match self {
            Self::Entry(call) | Self::EntryAs(EntryAs { call, .. }) => entry(&call.request),
            Self::Admit(call) | Self::AdmitAs(AdmitAs { call, .. }) => entry(&call.request),
            Self::Answer(call) => entry(&call.request),
            Self::Placement(_) => "Instance handover".into(),
            Self::Displaced(_) => "release of a displaced Group run".into(),
            Self::Reset(call) => instance_reset::subject(&call.request),
            Self::ResetResult(call) => instance_reset::subject(&call.request),
        }
    }
}

pub(super) fn apply(ctx: &ReducerContext, message: Message) -> Result<(), String> {
    match message {
        Message::Entry(call) => request_entry(ctx, call.request, EntryFacts::default()),
        Message::EntryAs(EntryAs { call, facts }) => request_entry(ctx, call.request, facts),
        Message::AdmitAs(AdmitAs { call, facts }) => {
            admit(ctx, call.source, call.request, call.party, facts)
        }
        Message::Admit(call) => admit(
            ctx,
            call.source,
            call.request,
            call.party,
            EntryFacts::default(),
        ),
        Message::Answer(call) => answer(ctx, call.request, call.admitted),
        Message::Placement(change) => instance_allocation::place(ctx, change),
        Message::Displaced(call) => instance_allocation::displace(ctx, call),
        Message::Reset(call) => instance_reset::reset(ctx, call.request, call.party),
        Message::ResetResult(call) => instance_reset::reset_result(ctx, call.request, call.result),
    }
}

/// Settles a kind 11 call that was not Accepted. The target committed nothing, so an entry ends
/// refused at once, an admission tells its source why, a reset target answers that it could not
/// reset, and an answer or a reset result is left to its deadline.
pub(super) fn answered(
    ctx: &ReducerContext,
    _target: Identity,
    message: Message,
    outcome: Outcome,
) -> Answer {
    if matches!(message, Message::Placement(_) | Message::Displaced(_))
        && matches!(outcome, Outcome::Undelivered(_))
    {
        return Answer::Resend;
    }
    let reason = match outcome {
        Outcome::Accepted => return Answer::Settled,
        Outcome::Refused(reason) | Outcome::Undelivered(reason) => reason,
        Outcome::Abandoned(abandonment) => abandonment.reason("not a Peer Shard"),
    };
    let settled = match message {
        Message::Entry(call) | Message::EntryAs(EntryAs { call, .. }) => {
            finish(ctx, &call.request, &Admitted::refused(&reason), None)
        }
        Message::Admit(call) | Message::AdmitAs(AdmitAs { call, .. }) => {
            refuse_admission(ctx, call.source, call.request, reason);
            Ok(())
        }
        Message::Reset(call) => instance_reset::target_failed(ctx, call.request),
        Message::Answer(_)
        | Message::ResetResult(_)
        | Message::Placement(_)
        | Message::Displaced(_) => Ok(()),
    };
    if let Err(error) = settled {
        spacetimedb::log::error!("an Instance call's failure did not settle: {error}");
    }
    Answer::Settled
}

/// The outbox of entries from before Peer Calls, like `game_world_instance_entry` and
/// `game_instance_entry_answer`. No production path writes them; their receivers and result
/// reducers stay until their rows drain (ADR 0010 decision 6).
#[table(accessor = game_realm_instance_entry, outbox(remote::idc_realm_instance_entry))]
pub struct RealmInstanceEntry {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    #[target]
    pub database: remote::Identity,
    pub request: Vec<u8>,
}

pub(crate) fn enter(
    ctx: &ReducerContext,
    guid: u64,
    trigger: u32,
    map: u32,
    pose: [f32; 4],
) -> bool {
    let Some(realm) = realm_shard(ctx).filter(|_| {
        super::instance_allocation::configured(ctx, map)
            || directory::transfer_destination(ctx, guid, map, 0).is_some()
    }) else {
        return false;
    };
    let Some(actor) = realm_party::facts(ctx, guid, true) else {
        return true;
    };
    if ctx.db.game_instance_entry().guid().find(guid).is_some() {
        return true;
    }
    // Refuse before the Realm allocates an Instance on another Shard.
    if !super::instance_allocation::hosts(ctx, map, ctx.database_identity())
        && crate::world::too_large_gate(ctx, guid).is_err()
    {
        return true;
    }
    let id = directory::revision(ctx);
    queue_entry(ctx, realm, id, actor, trigger, map, pose)
        .expect("native admission has no pending entry");
    true
}

// A resurrection has a server-recorded destination instead of an entrance volume.
// Only a dead recipient with an accepted offer can complete this request.
const RESURRECTION: u32 = 0;

pub(crate) fn queue_resurrection(
    ctx: &ReducerContext,
    guid: u64,
    map: u32,
    pose: [f32; 4],
) -> bool {
    if !super::has_world_session(ctx, guid)
        || ctx.db.game_instance_entry().guid().find(guid).is_some()
    {
        return false;
    }
    enter(ctx, guid, RESURRECTION, map, pose)
}

pub(crate) fn resurrection_pending(ctx: &ReducerContext, guid: u64) -> bool {
    ctx.db
        .game_instance_entry()
        .guid()
        .find(guid)
        .and_then(|entry| admission(&entry.request).ok())
        .is_some_and(|a| a.request.trigger == RESURRECTION && a.request.actor.connection != 0)
}

pub(super) fn enter_package(
    ctx: &ReducerContext,
    id: u64,
    actor: PartyCharacter,
    trigger: u32,
    destination: crate::transfer::Destination,
) -> Result<(), String> {
    let realm = realm_shard(ctx).ok_or("Instance admission requires a Realm Shard")?;
    queue_entry(
        ctx,
        realm,
        id,
        actor,
        trigger,
        destination.map_id,
        [destination.x, destination.y, destination.z, destination.o],
    )
}

fn queue_entry(
    ctx: &ReducerContext,
    realm: Identity,
    id: u64,
    actor: PartyCharacter,
    trigger: u32,
    map: u32,
    pose: [f32; 4],
) -> Result<(), String> {
    let guid = actor.guid;
    if ctx.db.game_instance_entry().guid().find(guid).is_some() {
        return Err("Instance admission is already pending".into());
    }
    let locked = crate::raid_lockout::destination(ctx, guid, map);
    let facts = EntryFacts {
        gm: crate::auth::is_game_master(ctx, guid),
        locked: locked.is_some(),
    };
    let binding = locked.map(|(run, host)| (run, Some(host))).or_else(|| {
        ctx.db
            .game_instance_binding()
            .by_character()
            .filter(guid)
            .find(|binding| binding.map_id == map)
            .map(|binding| (binding.instance_id, binding.world))
    });
    let expires = ctx.timestamp.to_micros_since_unix_epoch() + ADMISSION_MICROS;
    let request = bsatn::to_vec(&Admission {
        request: Request {
            id,
            actor,
            map,
            binding: binding.map_or(0, |(instance, _)| instance),
            trigger,
            x: pose[0],
            y: pose[1],
            z: pose[2],
            o: pose[3],
            expires,
        },
        binding_world: binding.and_then(|(_, world)| world),
        queued_group: Some(crate::group::group_of(ctx, guid).map_or(0, |member| member.group_id)),
    })
    .expect("Instance entry encodes");
    ctx.db.game_instance_entry().insert(InstanceEntry {
        id,
        scheduled_at: (ctx.timestamp + TimeDuration::from_micros(ADMISSION_MICROS)).into(),
        guid,
        request: request.clone(),
    });
    let call = EntryCall { request };
    let message = if facts.gm || facts.locked {
        Message::EntryAs(EntryAs { call, facts })
    } else {
        Message::Entry(call)
    };
    peer_call::try_send(ctx, realm, &message)?;
    Ok(())
}

fn decode(ctx: &ReducerContext, bytes: &[u8]) -> Result<Admission, String> {
    let admission = admission(bytes)?;
    let request = &admission.request;
    if ctx.timestamp.to_micros_since_unix_epoch() >= request.expires {
        return Err("Instance admission expired".into());
    }
    if !instance::is_dungeon_map(request.map)
        || ![request.x, request.y, request.z, request.o]
            .iter()
            .all(|value| value.is_finite())
    {
        return Err("invalid dungeon destination".into());
    }
    Ok(admission)
}

#[table(accessor = game_world_instance_entry, outbox(remote::idc_world_instance_entry))]
pub struct WorldInstanceEntry {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    #[target]
    pub database: remote::Identity,
    pub source: remote::Identity,
    pub request: Vec<u8>,
    pub party: Vec<u8>,
}

#[reducer]
pub fn idc_realm_instance_entry(ctx: &ReducerContext, request: Vec<u8>) -> Result<(), String> {
    request_entry(ctx, request, EntryFacts::default())
}

fn request_entry(ctx: &ReducerContext, request: Vec<u8>, facts: EntryFacts) -> Result<(), String> {
    directory::require_world(ctx)?;
    let admission = decode(ctx, &request)?;
    let decoded = admission.request;
    if realm_party::current(ctx, &decoded.actor) != Some(ctx.sender()) {
        return Err("World Session changed".into());
    }
    let bound_world = (decoded.binding != 0)
        .then(|| {
            admission.binding_world.or_else(|| {
                ctx.db
                    .game_map_owner()
                    .map_id()
                    .find(decoded.map)
                    .map(|owner| owner.world)
            })
        })
        .flatten();
    let world = if facts.locked {
        bound_world
            .filter(|host| {
                super::instance_allocation::hosts(ctx, decoded.map, *host)
                    && crate::peer::is_peer(ctx, *host)
            })
            .ok_or("the saved raid host is unavailable")?
    } else {
        super::instance_allocation::select(
            ctx,
            decoded.actor.guid,
            decoded.map,
            bound_world.map(|world| (decoded.binding, world)),
        )?
    };
    #[allow(unused_mut, reason = "the test fixture pads the snapshot")]
    let mut snapshot = realm_party::snapshot(ctx, decoded.actor.guid);
    #[cfg(feature = "package_test_fixture")]
    snapshot.extend(super::peer_call::fixture::admission_padding(ctx));
    let party = bsatn::to_vec(&AdmissionParty {
        group: crate::group::group_of(ctx, decoded.actor.guid).map_or(0, |member| member.group_id),
        snapshot,
    })
    .expect("Instance admission Group encodes");
    // A raid's snapshot is tens of KB. One over the Message Ceiling refuses the entry, so its
    // source refuses the entry at once.
    let call = AdmitCall {
        source: ctx.sender(),
        request,
        party,
    };
    let message = if facts.gm || facts.locked {
        Message::AdmitAs(AdmitAs { call, facts })
    } else {
        Message::Admit(call)
    };
    peer_call::try_send(ctx, world, &message)?;
    Ok(())
}

#[table(accessor = game_instance_entry_lease, scheduled(expire_instance_entry_lease))]
pub struct InstanceEntryLease {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub scheduled_at: ScheduleAt,
    pub source: Identity,
    pub request_id: u64,
    pub guid: u64,
    pub connection: u128,
    pub instance_id: u64,
    pub map_id: u32,
    pub expires: i64,
    #[default(false)]
    pub gm: bool,
}
crate::virtual_clock_exempt!(game_instance_entry_lease);

#[table(accessor = game_instance_entry_answer, outbox(remote::idc_instance_entry_answer))]
pub struct InstanceEntryAnswer {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    #[target]
    pub database: remote::Identity,
    pub request: Vec<u8>,
    pub instance_id: u64,
    pub error: String,
}

crate::outside_table_catalog!(
    game_instance_entry,
    game_realm_instance_entry,
    game_world_instance_entry,
    game_instance_entry_lease,
    game_instance_entry_answer
);

#[reducer]
pub fn idc_world_instance_entry(
    ctx: &ReducerContext,
    source: Identity,
    request: Vec<u8>,
    party: Vec<u8>,
) -> Result<(), String> {
    admit(ctx, source, request, party, EntryFacts::default())
}

fn admit(
    ctx: &ReducerContext,
    source: Identity,
    request: Vec<u8>,
    party: Vec<u8>,
    facts: EntryFacts,
) -> Result<(), String> {
    require_sender(ctx, realm_shard(ctx))?;
    let admission = decode(ctx, &request)?;
    let decoded = admission.request;
    if !directory::owns_map(ctx, decoded.map)
        || (!crate::peer::is_peer(ctx, source) && source != ctx.database_identity())
    {
        return Err("Instance Shard routing changed".into());
    }
    let guid = decoded.actor.guid;
    let party: AdmissionParty = peer_call::decode(&party)?;
    realm_party::apply_snapshot(ctx, &party.snapshot)?;
    if crate::group::group_of(ctx, guid).map_or(0, |member| member.group_id) != party.group {
        return Err("Group changed during Instance admission".into());
    }
    let joined_after_queue = admission
        .queued_group
        .is_some_and(|queued| queued != party.group)
        && joins_as_member(ctx, guid, party.group);
    if source == ctx.database_identity() {
        if !ctx
            .db
            .game_instance_entry()
            .id()
            .find(decoded.id)
            .is_some_and(|pending| pending.guid == guid && pending.request == request)
        {
            return Err("Instance admission is no longer pending".into());
        }
        if decoded.actor.connection == 0 {
            super::package_relocation::validate_admission(ctx, decoded.id)?;
        } else if !super::rollback::connection_holds(
            ctx,
            ConnectionId::from_u128(decoded.actor.connection),
            guid,
        ) || super::is_teleporting(ctx, guid)
        {
            return Err("World Session changed".into());
        }
        if crate::taxi::is_in_flight(ctx, guid) || super::payment_pending(ctx, guid) {
            return Err("Character cannot enter an Instance yet".into());
        }
        let actor = super::available_entity(ctx, guid).map_err(|error| error.to_string())?;
        if !entry_origin_valid(ctx, &decoded, &actor) {
            return Err("Character left the Instance entrance".into());
        }
    } else if crate::helpers::character_by_guid(ctx, guid).is_some()
        || crate::transfer::is_in_transit(ctx, guid)
    {
        return Err("destination already holds this Character".into());
    }
    let binding_world = admission.binding_world.or_else(|| {
        ctx.db
            .game_map_owner()
            .map_id()
            .find(decoded.map)
            .map(|owner| owner.world)
    });
    if facts.locked && (decoded.binding == 0 || binding_world != Some(ctx.database_identity())) {
        return Err("the raid lockout belongs to another host".into());
    }
    if !facts.locked
        && decoded.binding != 0
        && binding_world == Some(ctx.database_identity())
        && !joined_after_queue
    {
        instance::bind_character(
            ctx,
            guid,
            decoded.binding,
            decoded.map,
            ctx.database_identity(),
        );
    }
    let remote = (source != ctx.database_identity()).then(|| instance::RemoteEntrant {
        account: decoded.actor.account_id,
        alive: decoded
            .actor
            .stats
            .as_ref()
            .is_none_or(|stats| stats.alive()),
        gm: facts.gm,
        locked: facts.locked.then_some(decoded.binding),
    });
    let instance_id = instance::resolve_entry(ctx, guid, decoded.map, remote)?;
    if let Some(mut instance) = ctx.db.game_instance().instance_id().find(instance_id) {
        instance.last_empty_at_micros = 0;
        ctx.db.game_instance().instance_id().update(instance);
    }
    // Bindings travel with the Character; the admission reservation holds this run until import.
    ctx.db
        .game_instance_binding()
        .by_character()
        .filter(guid)
        .filter(|binding| binding.map_id == decoded.map)
        .collect::<Vec<_>>()
        .into_iter()
        .for_each(|binding| {
            ctx.db.game_instance_binding().id().delete(binding.id);
        });
    ctx.db
        .game_instance_entry_lease()
        .insert(InstanceEntryLease {
            id: 0,
            scheduled_at: spacetimedb::Timestamp::from_micros_since_unix_epoch(decoded.expires)
                .into(),
            source,
            request_id: decoded.id,
            guid,
            connection: decoded.actor.connection,
            instance_id,
            map_id: decoded.map,
            expires: decoded.expires,
            gm: facts.gm,
        });
    let admitted = Admitted::Instance(instance_id);
    if source == ctx.database_identity() {
        finish(ctx, &request, &admitted, Some(source))?;
        return Ok(());
    }
    let answer = AnswerCall { request, admitted };
    peer_call::try_send(ctx, source, &Message::Answer(answer))?;
    Ok(())
}

/// vmangos `Group::AddMember` resets the runs of a member that does not lead the Group it joins.
fn joins_as_member(ctx: &ReducerContext, guid: u64, group: u64) -> bool {
    ctx.db
        .game_group()
        .group_id()
        .find(group)
        .is_some_and(|group| group.leader_guid != guid)
}

#[reducer(on_result(game_world_instance_entry))]
pub fn world_instance_entry_answered(
    ctx: &ReducerContext,
    call: WorldInstanceEntry,
    result: Result<(), String>,
) -> Result<(), String> {
    crate::peer::require_host_result(ctx)?;
    world_instance_entry_result(ctx, call, result);
    Ok(())
}

fn world_instance_entry_result(
    ctx: &ReducerContext,
    call: WorldInstanceEntry,
    result: Result<(), String>,
) {
    if let Err(error) = result {
        refuse_admission(ctx, call.source.0, call.request, error);
    }
}

// The Instance host did not admit the entry or could not run it; its source hears why.
fn refuse_admission(ctx: &ReducerContext, source: Identity, request: Vec<u8>, reason: String) {
    let answer = AnswerCall {
        request,
        admitted: Admitted::refused(&reason),
    };
    if let Err(oversized) = peer_call::try_send(ctx, source, &Message::Answer(answer)) {
        spacetimedb::log::error!(
            "an Instance entry refusal waits for admission expiry: {oversized}"
        );
    }
}

#[reducer(on_result(game_realm_instance_entry))]
pub fn realm_instance_entry_answered(
    ctx: &ReducerContext,
    call: RealmInstanceEntry,
    result: Result<(), String>,
) -> Result<(), String> {
    crate::peer::require_host_result(ctx)?;
    realm_instance_entry_result(ctx, call, result);
    Ok(())
}

// Logs a stored entry it cannot finish instead of failing, which would lose the call; the entry's
// deadline then ends it.
fn realm_instance_entry_result(
    ctx: &ReducerContext,
    call: RealmInstanceEntry,
    result: Result<(), String>,
) {
    if let Err(error) = result {
        if let Err(unreadable) = finish(ctx, &call.request, &Admitted::refused(&error), None) {
            spacetimedb::log::error!("Instance entry result cannot finish: {unreadable}");
        }
    }
}

#[reducer]
pub fn idc_instance_entry_answer(
    ctx: &ReducerContext,
    request: Vec<u8>,
    instance_id: u64,
    error: String,
) -> Result<(), String> {
    answer(ctx, request, Admitted::before_calls(instance_id, error))
}

fn answer(ctx: &ReducerContext, request: Vec<u8>, admitted: Admitted) -> Result<(), String> {
    if !crate::peer::is_peer(ctx, ctx.sender()) || realm_shard(ctx).is_none() {
        return Err("caller is not a Peer Shard".into());
    }
    let decoded = admission(&request)?.request;
    match admitted {
        Admitted::Refused(_) => require_sender(ctx, realm_shard(ctx))?,
        Admitted::Instance(_)
            if !super::instance_allocation::hosts(ctx, decoded.map, ctx.sender()) =>
        {
            return Err("Instance reply is from another map's Shard".into());
        }
        Admitted::Instance(_) => {}
    }
    finish(ctx, &request, &admitted, Some(ctx.sender()))?;
    Ok(())
}

fn finish(
    ctx: &ReducerContext,
    request: &[u8],
    admitted: &Admitted,
    world: Option<Identity>,
) -> Result<(), String> {
    let decoded = admission(request)?.request;
    if decoded.actor.connection != 0 {
        finish_native(ctx, request, admitted, world);
        if decoded.trigger == RESURRECTION
            && !resurrection_pending(ctx, decoded.actor.guid)
            && !super::is_teleporting(ctx, decoded.actor.guid)
        {
            crate::spell::scheduler::finish_delayed_resurrection(ctx, decoded.actor.guid);
        }
    } else if ctx
        .db
        .game_instance_entry()
        .id()
        .find(decoded.id)
        .is_some_and(|pending| pending.request == request)
    {
        if ctx.timestamp.to_micros_since_unix_epoch() >= decoded.expires {
            super::package_relocation::expired(ctx, decoded.id);
        } else {
            let (instance, reason) = match admitted {
                Admitted::Instance(instance) => (*instance, ""),
                Admitted::Refused(reason) => (0, reason.as_str()),
            };
            #[cfg(feature = "package_test_fixture")]
            super::peer_call::fixture::instance_settled(
                ctx,
                decoded.actor.guid,
                &format!(
                    "package {}",
                    if reason.is_empty() {
                        "admitted"
                    } else {
                        "refused"
                    }
                ),
            );
            super::package_relocation::admitted(ctx, decoded.id, world, instance, reason)?;
        }
        ctx.db.game_instance_entry().id().delete(decoded.id);
    }
    Ok(())
}

fn entry_origin_valid(ctx: &ReducerContext, request: &Request, actor: &crate::WorldEntity) -> bool {
    if request.trigger == RESURRECTION && request.actor.connection != 0 {
        return actor.dead
            && crate::ghost::death(ctx, actor.guid).is_some_and(|row| row.accepted.is_some());
    }
    let Some(trigger) = ctx.db.game_area_trigger().id().find(request.trigger) else {
        return false;
    };
    actor.map_id == trigger.map_id
        && crate::areatrigger::AreaTriggerVolume::of(&trigger).contains_client_position(
            [trigger.x, trigger.y, trigger.z],
            crate::world::position(ctx, actor).point().into(),
        )
}

fn finish_native(
    ctx: &ReducerContext,
    request: &[u8],
    admitted: &Admitted,
    world: Option<Identity>,
) {
    let (instance_id, refused) = match admitted {
        Admitted::Instance(instance) => (*instance, false),
        Admitted::Refused(_) => (0, true),
    };
    let Ok(decoded) = decode(ctx, request) else {
        return;
    };
    let decoded = decoded.request;
    let Some(pending) = ctx
        .db
        .game_instance_entry()
        .id()
        .find(decoded.id)
        .filter(|pending| pending.request == request)
    else {
        return;
    };
    ctx.db.game_instance_entry().id().delete(pending.id);
    #[cfg(feature = "package_test_fixture")]
    super::peer_call::fixture::instance_settled(
        ctx,
        pending.guid,
        if refused { "refused" } else { "admitted" },
    );
    let connection = ConnectionId::from_u128(decoded.actor.connection);
    if !super::rollback::connection_holds(ctx, connection, pending.guid)
        || super::is_teleporting(ctx, pending.guid)
    {
        return;
    }
    if let Some(refusal) = admitted.entry_refusal() {
        super::instance::abort_entry(ctx, pending.guid, decoded.map, refusal);
        return;
    }
    let remote = world.filter(|world| *world != ctx.database_identity());
    if refused
        || remote.is_some_and(|world| !crate::peer::is_peer(ctx, world))
        || crate::taxi::is_in_flight(ctx, pending.guid)
        || super::payment_pending(ctx, pending.guid)
        || (remote.is_some() && super::realm_result_pending(ctx, pending.guid))
    {
        notice(ctx, connection);
        return;
    }
    let Ok(actor) = super::available_entity(ctx, pending.guid) else {
        return;
    };
    let saved = crate::raid_lockout::destination(ctx, pending.guid, decoded.map);
    if saved.is_some_and(|(run, host)| run != instance_id || Some(host) != world) {
        return;
    }
    if !entry_origin_valid(ctx, &decoded, &actor) {
        return;
    }
    if decoded.trigger == 0 {
        // A spent Summon Offer, with no entrance volume. Recheck that its
        // lockout and the accepting player's standing still permit the port.
        if saved.is_none() || actor.dead || actor.in_combat() {
            return;
        }
    } else {
        let Some(trigger) = ctx.db.game_area_trigger().id().find(decoded.trigger) else {
            return;
        };
        if actor.map_id != trigger.map_id
            || !crate::areatrigger::AreaTriggerVolume::of(&trigger).contains_client_position(
                [trigger.x, trigger.y, trigger.z],
                crate::world::position(ctx, &actor).point().into(),
            )
        {
            return;
        }
    }
    if let Err(refusal) = crate::world::teleport_gate(ctx, pending.guid, decoded.map, instance_id) {
        spacetimedb::log::warn!(
            "instance entry: {} admitted to instance {instance_id} but teleport refused: {refusal}",
            pending.guid
        );
        if instance::raid_entry_refused(ctx, pending.guid, decoded.map) {
            super::instance::raid_group_required(ctx, pending.guid);
        } else {
            notice(ctx, connection);
        }
        return;
    }
    instance::bind_character(
        ctx,
        pending.guid,
        instance_id,
        decoded.map,
        world.unwrap_or(ctx.database_identity()),
    );
    let (x, y, z, o) = if decoded.trigger == RESURRECTION
        && crate::ghost::death(ctx, pending.guid)
            .and_then(|row| row.accepted)
            .is_some_and(|offer| offer.offered_run != instance_id)
    {
        let Some(portal) = crate::areatrigger::resurrection_entrance(ctx, decoded.map)
            .filter(|portal| portal.target_map == decoded.map)
        else {
            return;
        };
        (portal.x, portal.y, portal.z, portal.o)
    } else {
        (decoded.x, decoded.y, decoded.z, decoded.o)
    };
    if let Err(refusal) =
        crate::world::teleport(ctx, pending.guid, decoded.map, instance_id, [x, y, z, o])
    {
        spacetimedb::log::warn!(
            "instance entry: {} admitted to instance {instance_id} but teleport refused: {refusal}",
            pending.guid
        );
    }
    if world == Some(ctx.database_identity()) && actor.map_id == decoded.map {
        arrived(ctx, pending.guid, decoded.map, instance_id);
    }
}

pub(super) fn notice(ctx: &ReducerContext, connection: ConnectionId) {
    let _ = super::send(
        ctx,
        connection,
        ServerOpcodeMessage::SMSG_NOTIFICATION(Box::new(SMSG_NOTIFICATION {
            notification: "Unable to enter that dungeon. Please try again.".into(),
        })),
        false,
    );
}

#[reducer]
pub fn expire_instance_entry(ctx: &ReducerContext, entry: InstanceEntry) {
    if !crate::time::scheduler_authorized(ctx) {
        return;
    }
    if let Some(pending) = ctx.db.game_instance_entry().id().find(entry.id) {
        ctx.db.game_instance_entry().id().delete(entry.id);
        #[cfg(feature = "package_test_fixture")]
        super::peer_call::fixture::instance_settled(ctx, pending.guid, "expired");
        if let Ok(admission) = admission(&pending.request) {
            let request = admission.request;
            if request.actor.connection == 0 {
                super::package_relocation::expired(ctx, request.id);
                return;
            }
            if request.trigger == RESURRECTION {
                crate::spell::scheduler::finish_delayed_resurrection(ctx, pending.guid);
            }
            let connection = ConnectionId::from_u128(request.actor.connection);
            if super::rollback::connection_holds(ctx, connection, pending.guid) {
                notice(ctx, connection);
            }
        }
    }
}

#[reducer]
pub fn expire_instance_entry_lease(ctx: &ReducerContext, lease: InstanceEntryLease) {
    if crate::time::scheduler_authorized(ctx) {
        ctx.db.game_instance_entry_lease().id().delete(lease.id);
    }
}

pub(super) fn imported(
    ctx: &ReducerContext,
    guid: u64,
    connection: u128,
    map: u32,
    instance_id: u64,
    request_id: Option<u64>,
) -> Result<(), String> {
    if !instance::is_dungeon_map(map) {
        return Ok(());
    }
    let now = ctx.timestamp.to_micros_since_unix_epoch();
    let lease = ctx
        .db
        .game_instance_entry_lease()
        .iter()
        .find(|lease| {
            lease.source == ctx.sender()
                && request_id.is_none_or(|id| lease.request_id == id)
                && lease.guid == guid
                && lease.connection == connection
                && lease.map_id == map
                && lease.instance_id == instance_id
                && lease.expires > now
        })
        .ok_or("dungeon admission is missing or expired")?;
    if !ctx
        .db
        .game_instance()
        .instance_id()
        .find(instance_id)
        .is_some_and(|instance| instance.map_id == map && !instance.reset_requested)
    {
        return Err("dungeon Instance has expired".into());
    }
    realm_party::restore(ctx, guid);
    instance::bind_character(ctx, guid, instance_id, map, ctx.database_identity());
    instance::remember_solo(ctx, guid, map, instance_id);
    ctx.db.game_instance_entry_lease().id().delete(lease.id);
    Ok(())
}

pub(super) fn arrived(ctx: &ReducerContext, guid: u64, map: u32, instance: u64) {
    instance::remember_solo(ctx, guid, map, instance);
    let leases = ctx.db.game_instance_entry_lease();
    let ids: Vec<_> = leases
        .iter()
        .filter(|lease| {
            lease.source == ctx.database_identity()
                && lease.guid == guid
                && lease.map_id == map
                && lease.instance_id == instance
        })
        .map(|lease| lease.id)
        .collect();
    for id in ids {
        leases.id().delete(id);
    }
}

/// Instances a Character is entering: admitted but not imported, or imported but not in the world.
pub(crate) fn entering(ctx: &ReducerContext) -> Vec<(u64, u64, bool)> {
    use super::handoff::game_native_handoff;
    use crate::game_character;

    let now = ctx.timestamp.to_micros_since_unix_epoch();
    let mut entering: Vec<(u64, u64, bool)> = ctx
        .db
        .game_native_handoff()
        .iter()
        .filter(|handoff| handoff.transfer_id != 0)
        .filter_map(|handoff| handoff.character_guid)
        .chain(super::package_relocation::arriving(ctx))
        .filter_map(|guid| ctx.db.game_character().guid().find(guid))
        .map(|character| (character.pending_instance_id, character.guid, false))
        .filter(|(instance, _, _)| *instance != 0)
        .collect();
    entering.extend(
        ctx.db
            .game_instance_entry_lease()
            .iter()
            .filter(|lease| lease.expires > now)
            .map(|lease| (lease.instance_id, lease.guid, lease.gm)),
    );
    entering
}

/// What a login or World Port entry did about a reaped Instance.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ReapedReturn {
    /// The Character stays where it is, or its reaped Instance's fallback is on this Shard.
    Stays,
    /// A refused login is waiting for the World Port acknowledgement.
    Redirected,
    /// The Character left for another Shard.
    Departed,
    /// The Character was too large to leave for another Shard and was placed on this one.
    Refuge,
}

pub(super) fn return_from_reaped(
    ctx: &ReducerContext,
    connection: &super::NativeWorldConnection,
    guid: u64,
    entry: crate::character::WorldEntry,
    teleport_counter: u32,
) -> Result<ReapedReturn, String> {
    use crate::game_character;
    let character =
        crate::helpers::character_by_guid(ctx, guid).ok_or("Character no longer exists")?;
    let character_account = character.account_id;
    let origin = super::teleport::NativeTeleportOrigin {
        map_id: character.map_id,
        instance_id: character.pending_instance_id,
        zone_id: character.zone_id,
        x: character.x,
        y: character.y,
        z: character.z,
        orientation: character.orientation,
    };
    let mut character = character;
    // Resolve a saved battleground exit before choosing the destination World Shard.
    if crate::character::restore_home_and_battleground(ctx, &mut character, entry)? {
        character = ctx.db.game_character().guid().update(character);
    }
    if let Some(refusal) = crate::character::restore_reaped_instance(ctx, &mut character, entry) {
        let remote = directory::transfer_target(ctx, character.map_id).is_some();
        // Preserve the local refuge path below for a Character too large to move.
        if !remote || super::transfer::measure_transfer(ctx, guid).verdict.is_ok() {
            super::world::redirect_login(ctx, connection, character, origin, refusal)?;
            return Ok(ReapedReturn::Redirected);
        }
    }
    if entry == crate::character::WorldEntry::Login {
        if crate::taxi::restore_at_login(ctx, &mut character) {
            character = ctx.db.game_character().guid().update(character);
        }
        let _ = crate::transport::restore(ctx, &mut character);
    }
    // An unbound dungeon visitor can already have an exit on another Shard saved at logout.
    let saved_exit = entry == crate::character::WorldEntry::Login
        && character.pending_instance_id == 0
        && !directory::owns_map(ctx, character.map_id);
    if (character.map_id != origin.map_id || saved_exit)
        && directory::transfer_target(ctx, character.map_id).is_some()
    {
        ctx.db.game_character().guid().update(character);
        return match super::transfer::begin_character(
            ctx,
            connection,
            character_account,
            guid,
            teleport_counter,
            Some(origin),
            entry == crate::character::WorldEntry::WorldPort,
        )? {
            Departure::Started => Ok(ReapedReturn::Departed),
            Departure::Local => Err("Instance return has no destination World Shard".into()),
            Departure::TooLarge(too_large) => {
                let mut character = crate::helpers::character_by_guid(ctx, guid)
                    .ok_or("Character no longer exists")?;
                let refuge = local_refuge(ctx, &character, &origin).ok_or_else(|| {
                    format!(
                        "Character {guid} cannot leave its reaped Instance for another Shard and \
                         this Shard has no open-world map to hold it: {too_large}"
                    )
                })?;
                spacetimedb::log::warn!(
                    "Character {guid} leaves its reaped Instance for map {} on this Shard: {too_large}",
                    refuge.map
                );
                crate::transport::forget_saved(ctx, guid);
                character.map_id = refuge.map;
                character.pending_instance_id = 0;
                character.x = refuge.x;
                character.y = refuge.y;
                character.z = refuge.z;
                character.orientation = refuge.o;
                if let Some(zone) = crate::terrain::zone_id_at(ctx, refuge.map, refuge.x, refuge.y)
                {
                    character.zone_id = zone;
                }
                ctx.db.game_character().guid().update(character);
                Ok(ReapedReturn::Refuge)
            }
        };
    }
    Ok(ReapedReturn::Stays)
}

/// Where a Character too large to leave a reaped Instance at `reaped` can always enter on this
/// Shard: its home bind, or else a graveyard of its team on an open-world map this Shard holds.
fn local_refuge(
    ctx: &ReducerContext,
    character: &crate::character::Character,
    reaped: &super::teleport::NativeTeleportOrigin,
) -> Option<crate::graveyard::Graveyard> {
    let holds = |map: u32| {
        !lyracore_shared::instance::has_instance_population(map)
            && directory::owns_map(ctx, map)
            && directory::transfer_destination(ctx, character.guid, map, 0).is_none()
    };
    if holds(character.home_map) {
        return Some(crate::graveyard::Graveyard {
            map: character.home_map,
            x: character.home_x,
            y: character.home_y,
            z: character.home_z,
            o: 0.0,
        });
    }
    crate::graveyard::team_graveyard_held(
        ctx,
        reaped.map_id,
        reaped.x,
        reaped.y,
        character.race,
        holds,
    )
}

/// Builds entries for `peer_call::fixture`, which drives Instance entry without World Sessions; a
/// fixture Character `guid` has Account `guid` and connection `guid`, or connection 0 as a Package
/// Character.
#[cfg(feature = "package_test_fixture")]
pub(super) mod fixture_parts {
    use super::*;

    pub(in crate::native) fn actor(guid: u64, world: Identity) -> PartyCharacter {
        PartyCharacter {
            guid,
            account_id: guid,
            connection: u128::from(guid),
            world,
            name: format!("Delver{guid}"),
            race: 1,
            class: 1,
            chat_tag: 0,
            identity: Identity::ZERO,
            online: true,
            stats: None,
            revision: 1,
        }
    }

    /// The `Admission` bytes of entry `id` of Character `guid` on `world` to dungeon `map`.
    pub(in crate::native) fn admission(
        id: u64,
        guid: u64,
        world: Identity,
        map: u32,
        expires: i64,
        package: bool,
    ) -> Vec<u8> {
        let mut actor = actor(guid, world);
        if package {
            actor.connection = 0;
        }
        bsatn::to_vec(&Admission {
            request: Request {
                id,
                actor,
                map,
                binding: 0,
                trigger: 0,
                x: 1.0,
                y: 1.0,
                z: 1.0,
                o: 0.0,
                expires,
            },
            binding_world: None,
            queued_group: Some(0),
        })
        .expect("Instance entry encodes")
    }

    /// Holds the entry as pending until `expires`, when its deadline settles it.
    pub(in crate::native) fn hold(
        ctx: &ReducerContext,
        id: u64,
        guid: u64,
        request: Vec<u8>,
        expires: i64,
    ) {
        ctx.db.game_instance_entry().guid().delete(guid);
        ctx.db.game_instance_entry().insert(InstanceEntry {
            id,
            scheduled_at: spacetimedb::Timestamp::from_micros_since_unix_epoch(expires).into(),
            guid,
            request,
        });
    }

    pub(in crate::native) fn entry(request: Vec<u8>) -> Message {
        Message::Entry(EntryCall { request })
    }

    pub(in crate::native) fn party(ctx: &ReducerContext, guid: u64) -> Vec<u8> {
        bsatn::to_vec(&AdmissionParty {
            group: 0,
            snapshot: realm_party::snapshot(ctx, guid),
        })
        .expect("Instance admission Group encodes")
    }
}

#[cfg(test)]
mod tests {
    use super::{instance::EntryRefusal, Admitted};

    #[test]
    fn remote_entry_preserves_gameplay_refusals_only() {
        assert!(matches!(
            Admitted::refused(&EntryRefusal::Full.to_string()).entry_refusal(),
            Some(EntryRefusal::Full)
        ));
        assert!(matches!(
            Admitted::refused(&EntryRefusal::InCombat.to_string()).entry_refusal(),
            Some(EntryRefusal::InCombat)
        ));
        assert!(Admitted::refused("Instance admission expired")
            .entry_refusal()
            .is_none());
        assert!(Admitted::Instance(7).entry_refusal().is_none());
    }
}
