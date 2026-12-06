use spacetimedb::{
    reducer, sats::bsatn, table, Identity, ReducerContext, ScheduleAt, SpacetimeType, Table,
};

use super::{
    directory::{self, game_character_directory},
    instance_shard, package_actor,
    peer_call::{self, Answer, Outcome},
};
use crate::{
    auth::game_account,
    game_character,
    package_account::game_package_account,
    peer::{is_peer, realm_shard, world_shard},
    remote_bindings::peer as remote,
    transfer::{self, game_transfer_in, game_transfer_out, CtxShard, Destination},
};

#[derive(SpacetimeType, Clone, Debug, PartialEq, Eq)]
pub enum Relocation {
    Pending,
    Arrived(Identity),
    Refused(String),
}

#[table(accessor = game_package_relocation)]
pub struct PackageRelocation {
    #[primary_key]
    pub id: u64,
    #[index(btree)]
    pub package_name: String,
    #[index(btree)]
    pub guid: u64,
    pub trigger: u32,
    pub authority: u64,
    destination: Destination,
    pub result: Relocation,
}

#[derive(SpacetimeType, Clone, PartialEq, Eq)]
pub(crate) struct Crossing {
    id: u64,
    guid: u64,
    account_id: u64,
    package: String,
    realm: Identity,
    target: Identity,
    revision: u64,
}

impl Crossing {
    /// A Package's crossing from kind 13's crossing and the Package it names.
    pub(super) fn of(crossing: &super::transfer_call::Crossing, package: &str) -> Self {
        Self {
            id: crossing.id,
            guid: crossing.guid,
            account_id: crossing.account_id,
            package: package.into(),
            realm: crossing.realm,
            target: crossing.target,
            revision: crossing.revision,
        }
    }

    /// Kind 13's crossing and the Package it carries.
    pub(super) fn split(self) -> (super::transfer_call::Crossing, String) {
        (
            super::transfer_call::Crossing {
                id: self.id,
                guid: self.guid,
                account_id: self.account_id,
                realm: self.realm,
                target: self.target,
                revision: self.revision,
            },
            self.package,
        )
    }
}

#[table(accessor = game_package_arrival)]
pub struct PackageArrival {
    #[primary_key]
    pub id: u64,
    crossing: Crossing,
    source: Identity,
}

/// Characters this Shard imported whose bodies wait for Transfer release.
pub(super) fn arriving(ctx: &ReducerContext) -> Vec<u64> {
    ctx.db
        .game_package_arrival()
        .iter()
        .map(|arrival| arrival.crossing.guid)
        .collect()
}

#[derive(SpacetimeType)]
pub(super) struct Import {
    crossing: Crossing,
    account: Vec<u8>,
    blob: Vec<u8>,
}

impl Import {
    pub(super) fn into_parts(self) -> (Crossing, Vec<u8>, Vec<u8>) {
        (self.crossing, self.account, self.blob)
    }
}

/// A Package relocation step, kind 3's layout. Since ADR 0010 step 4.2 kind 13 carries it converted
/// to a `Crossing` and a `Traveller`; kind 3's rows still drain through `apply` and `answered`.
#[derive(SpacetimeType)]
pub(super) enum Message {
    Import(Import),
    Moved(Crossing),
    Release(Crossing),
}

impl Message {
    pub(super) fn import(crossing: Crossing, account: Vec<u8>, blob: Vec<u8>) -> Self {
        Self::Import(Import {
            crossing,
            account,
            blob,
        })
    }
}

impl peer_call::Call for Message {
    const KIND: peer_call::CallKind = peer_call::CallKind::PackageRelocation;

    fn subject(&self) -> String {
        let (step, crossing) = match self {
            Self::Import(import) => ("Import", &import.crossing),
            Self::Moved(crossing) => ("Moved", crossing),
            Self::Release(crossing) => ("Release", crossing),
        };
        format!(
            "{step} of Package relocation {} of Character {}",
            crossing.id, crossing.guid
        )
    }
}

#[table(accessor = game_package_relocation_delivery, outbox(remote::idc_package_relocation))]
pub struct RelocationDelivery {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    #[target]
    pub database: remote::Identity,
    pub message: Vec<u8>,
}

#[table(accessor = game_package_relocation_retry, scheduled(retry_package_relocation))]
pub struct RelocationRetry {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub scheduled_at: ScheduleAt,
    pub call: RelocationDelivery,
}

crate::outside_table_catalog!(
    game_package_relocation,
    game_package_arrival,
    game_package_relocation_delivery,
    game_package_relocation_retry
);
crate::virtual_clock_exempt!(game_package_relocation_retry);

fn send(ctx: &ReducerContext, target: Identity, message: Message) {
    #[cfg(feature = "package_test_fixture")]
    if super::transfer::has_fault(ctx, super::transfer::TransferFault::LegacyKind3) {
        peer_call::send(ctx, target, &message);
        return;
    }
    peer_call::send(ctx, target, &super::transfer_call::Message::of(message));
}

/// The relocation steps this Shard has not settled, with their targets: Peer Calls of kind 13 and
/// of kind 3 queued or waiting to resend, and rows of the outbox from before the channel.
fn unsettled_steps(ctx: &ReducerContext) -> Vec<(Identity, Message)> {
    let deliveries = ctx.db.game_package_relocation_delivery();
    let retries = ctx.db.game_package_relocation_retry();
    let before_channel = deliveries
        .iter()
        .chain(retries.iter().map(|retry| retry.call))
        .filter_map(|call| Some((call.database.0, peer_call::decode(&call.message).ok()?)));
    peer_call::unsettled::<super::transfer_call::Message>(ctx)
        .into_iter()
        .filter_map(|(target, message)| Some((target, message.package()?)))
        .chain(peer_call::unsettled::<Message>(ctx))
        .chain(before_channel)
        .collect()
}

fn route(
    ctx: &ReducerContext,
    package: &str,
    guid: u64,
    trigger: u32,
) -> Result<Destination, String> {
    if world_shard(ctx).is_some() || !crate::package_teardown::runs(ctx, package) {
        return Err("Package relocation requires an active Package on its World".into());
    }
    crate::sessionless::transfer_authority_gate(ctx, guid).map_err(|e| e.to_string())?;
    crate::sessionless::movement_gate(ctx, guid).map_err(|e| e.to_string())?;
    let character =
        crate::helpers::character_by_guid(ctx, guid).ok_or("Character is unavailable")?;
    if ctx
        .db
        .game_package_account()
        .account_id()
        .find(character.account_id)
        .is_none_or(|owner| owner.package_name != package)
    {
        return Err("Character belongs to another Package".into());
    }
    if crate::taxi::is_in_flight(ctx, guid) || super::realm_result_pending(ctx, guid) {
        return Err("Character transaction is settling".into());
    }
    let route = crate::areatrigger::area_trigger_route(ctx, trigger)
        .ok_or("AreaTrigger route is missing")?;
    let entity = crate::helpers::live_entity(ctx, guid).map_err(|e| e.to_string())?;
    let at = crate::world::position(ctx, &entity);
    if route.source_map != entity.map_id || !route.contains(at.x, at.y, at.z) {
        return Err("Character is outside the AreaTrigger".into());
    }
    crate::areatrigger::area_trigger_destination(ctx, trigger)
        .ok_or("AreaTrigger route is missing".into())
}

// Propagate an error to abort the calling reducer; success names a retained asynchronous result.
#[cfg_attr(not(has_packages), allow(dead_code))]
pub(crate) fn request_relocation(
    ctx: &ReducerContext,
    package: &str,
    guid: u64,
    trigger: u32,
) -> Result<u64, String> {
    let destination = route(ctx, package, guid, trigger)?;
    let requests = ctx.db.game_package_relocation();
    if requests.package_name().filter(package).count() >= 64 {
        return Err("consume completed Package relocations before requesting more".into());
    }
    if requests
        .guid()
        .filter(guid)
        .any(|row| row.result == Relocation::Pending)
    {
        return Err("Package relocation is already pending".into());
    }
    let actor = realm_shard(ctx)
        .map(|_| package_actor::local(ctx, guid))
        .transpose()?;
    let authority = actor
        .as_ref()
        .map_or(0, |(_, authority)| authority.revision);
    let id = *crate::auth::reserve_guids(ctx, 1, u64::MAX)?.start();
    let request = requests.insert(PackageRelocation {
        id,
        package_name: package.into(),
        guid,
        trigger,
        authority,
        destination,
        result: Relocation::Pending,
    });
    if crate::instance::is_dungeon_map(destination.map_id) {
        if let Some((actor, _)) = actor {
            instance_shard::enter_package(ctx, id, actor, trigger, destination)?;
        } else {
            crate::world::teleport_gate(ctx, guid, destination.map_id, 0)
                .map_err(|e| e.to_string())?;
            let instance =
                crate::instance::resolve_or_create_instance(ctx, guid, destination.map_id)?;
            begin(ctx, request, ctx.database_identity(), instance)?;
        }
    } else {
        let target = directory::transfer_destination(ctx, guid, destination.map_id, 0)
            .unwrap_or(ctx.database_identity());
        begin(ctx, request, target, 0)?;
    }
    Ok(id)
}

#[cfg_attr(not(has_packages), allow(dead_code))]
pub(crate) fn take_relocation_result(
    ctx: &ReducerContext,
    package: &str,
    id: u64,
) -> Result<Relocation, String> {
    let requests = ctx.db.game_package_relocation();
    let request = requests.id().find(id).ok_or("unknown Package relocation")?;
    if request.package_name != package {
        return Err("relocation belongs to another Package".into());
    }
    if request.result != Relocation::Pending {
        requests.id().delete(id);
    }
    Ok(request.result)
}

fn finish(ctx: &ReducerContext, id: u64, result: Relocation) {
    let requests = ctx.db.game_package_relocation();
    if let Some(mut request) = requests.id().find(id) {
        request.result = result;
        requests.id().update(request);
    }
}

pub(super) fn validate_admission(ctx: &ReducerContext, id: u64) -> Result<(), String> {
    let request = ctx
        .db
        .game_package_relocation()
        .id()
        .find(id)
        .filter(|r| r.result == Relocation::Pending)
        .ok_or("Package relocation is no longer pending")?;
    let destination = route(ctx, &request.package_name, request.guid, request.trigger)?;
    if destination != request.destination
        || package_actor::local(ctx, request.guid)?.1.revision != request.authority
    {
        return Err("Package relocation authority or AreaTrigger changed".into());
    }
    Ok(())
}

pub(super) fn admitted(
    ctx: &ReducerContext,
    id: u64,
    world: Option<Identity>,
    instance: u64,
    error: &str,
) -> Result<(), String> {
    let Some(request) = ctx
        .db
        .game_package_relocation()
        .id()
        .find(id)
        .filter(|r| r.result == Relocation::Pending)
    else {
        return Ok(());
    };
    let validation = (|| {
        if !error.is_empty() {
            return Err(error.to_string());
        }
        validate_admission(ctx, id)?;
        world
            .filter(|_| instance != 0)
            .ok_or("Instance admission is missing".into())
    })();
    match validation {
        Ok(world) => begin(ctx, request, world, instance),
        Err(error) => {
            finish(ctx, id, Relocation::Refused(error));
            Ok(())
        }
    }
}

pub(super) fn expired(ctx: &ReducerContext, id: u64) {
    finish(
        ctx,
        id,
        Relocation::Refused("Instance admission expired".into()),
    );
}

fn begin(
    ctx: &ReducerContext,
    request: PackageRelocation,
    target: Identity,
    instance: u64,
) -> Result<(), String> {
    let destination = Destination {
        instance_id: instance,
        ..request.destination
    };
    if target == ctx.database_identity() {
        if instance != 0 {
            crate::instance::bind_character(
                ctx,
                request.guid,
                instance,
                destination.map_id,
                target,
            );
        }
        crate::world::teleport(
            ctx,
            request.guid,
            destination.map_id,
            instance,
            [destination.x, destination.y, destination.z, destination.o],
        )
        .map_err(|e| e.to_string())?;
        instance_shard::arrived(ctx, request.guid, destination.map_id, instance);
        finish(ctx, request.id, Relocation::Arrived(target));
        return Ok(());
    }
    let realm = realm_shard(ctx).ok_or("Transfer requires a Realm Shard")?;
    if target == realm || !is_peer(ctx, target) {
        return Err("destination is not a Peer World Shard".into());
    }
    let character =
        crate::helpers::character_by_guid(ctx, request.guid).ok_or("Character is unavailable")?;
    let account = ctx
        .db
        .game_account()
        .id()
        .find(character.account_id)
        .ok_or("Package Account is missing")?;
    crate::trade::cancel_trade_for(ctx, request.guid);
    crate::duel::interrupt_duel_for(ctx, request.guid);
    if let Some(cast) = crate::spell::pending_cast(ctx, request.guid) {
        crate::spell::cancel_cast_attempt(ctx, request.guid, cast.scheduled_id);
    }
    crate::combat::disengage(ctx, request.guid);
    crate::actor::stop_movement(ctx, request.guid);
    transfer::apply_begin(
        &mut CtxShard { ctx },
        request.id,
        request.guid,
        destination,
        true,
    )?;
    let fence = ctx
        .db
        .game_transfer_out()
        .transfer_id()
        .find(request.id)
        .expect("Transfer created its source fence");
    let crossing = Crossing {
        id: request.id,
        guid: request.guid,
        account_id: account.id,
        package: request.package_name,
        realm,
        target,
        revision: directory::revision(ctx),
    };
    super::transfer::depart(
        ctx,
        request.id,
        request.guid,
        target,
        super::transfer::DeparturePassenger::Package(crossing.clone()),
    );
    let account = bsatn::to_vec(&account).expect("Package Account encodes");
    #[cfg(feature = "package_test_fixture")]
    let (account, blob) = {
        use super::transfer::{has_fault, TransferFault};
        if has_fault(ctx, TransferFault::LoseImport) {
            return Ok(());
        }
        let longer = |mut bytes: Vec<u8>, fault| {
            if has_fault(ctx, fault) {
                bytes.push(0);
            }
            bytes
        };
        (
            longer(account, TransferFault::TrailingAccountByte),
            longer(fence.blob, TransferFault::TrailingBlobByte),
        )
    };
    #[cfg(not(feature = "package_test_fixture"))]
    let blob = fence.blob;
    send(
        ctx,
        target,
        Message::Import(Import {
            crossing,
            account,
            blob,
        }),
    );
    Ok(())
}

fn require_source(ctx: &ReducerContext, crossing: &Crossing) -> Result<(), String> {
    if realm_shard(ctx) != Some(crossing.realm)
        || ctx.sender() == crossing.realm
        || crossing.target != ctx.database_identity()
    {
        return Err("Package Transfer source or destination does not match".into());
    }
    Ok(())
}

pub(super) fn apply(ctx: &ReducerContext, message: Message) -> Result<(), String> {
    match message {
        Message::Import(import) => {
            let crossing = import.crossing;
            require_source(ctx, &crossing)?;
            super::transfer::require_not_refused(ctx, crossing.id)?;
            if !crate::package_teardown::runs(ctx, &crossing.package) {
                return Err("Package is stopped on destination".into());
            }
            // Strict: kind 13 pins these layouts, and a longer layout must not decode silently.
            peer_call::decode::<crate::auth::Account>(&import.account)
                .map_err(|error| format!("the Import's Account does not decode: {error}"))?;
            let decoded: transfer::ExportBlob = peer_call::decode(&import.blob)
                .map_err(|error| format!("the Import's export blob does not decode: {error}"))?;
            let character = transfer::decode_character_row(crossing.id, &decoded.character_row)?;
            if decoded.transfer_id != crossing.id
                || decoded.character_guid != crossing.guid
                || character.guid != crossing.guid
                || character.account_id != crossing.account_id
                || character.online
                || ![
                    decoded.dest_x,
                    decoded.dest_y,
                    decoded.dest_z,
                    decoded.dest_o,
                ]
                .iter()
                .all(|v| v.is_finite())
                || !super::instance_allocation::hosts(ctx, decoded.dest_map_id, crossing.target)
                || (!crate::instance::is_dungeon_map(decoded.dest_map_id)
                    && decoded.dest_instance_id != 0)
            {
                return Err("Package Transfer destination or Character does not match".into());
            }
            if transfer::is_in_transit(ctx, crossing.guid)
                || crate::helpers::character_by_guid(ctx, crossing.guid).is_some()
            {
                return Err("destination already holds this Character".into());
            }
            crate::account_ownership::require_actor(
                ctx,
                crate::account_ownership::SessionActor {
                    guid: crossing.guid,
                    ownership: None,
                },
            )?;
            if ctx
                .db
                .game_account()
                .id()
                .find(crossing.account_id)
                .is_some_and(|account| account.banned)
            {
                return Err("Package Account is banned on destination".into());
            }
            let account =
                super::package_creation::store_account(ctx, &crossing.package, &import.account)?;
            if account.id != crossing.account_id || account.banned {
                return Err("Package Account cannot Transfer".into());
            }
            transfer::apply_import_blob(&mut CtxShard { ctx }, crossing.id, import.blob)?;
            instance_shard::imported(
                ctx,
                crossing.guid,
                0,
                decoded.dest_map_id,
                decoded.dest_instance_id,
                Some(crossing.id),
            )?;
            directory::observe_revision(ctx, crossing.revision);
            ctx.db.game_package_arrival().insert(PackageArrival {
                id: crossing.id,
                crossing,
                source: ctx.sender(),
            });
        }
        Message::Moved(crossing) => {
            directory::require_world(ctx)?;
            if crossing.realm != ctx.database_identity()
                || ctx
                    .db
                    .game_package_account()
                    .account_id()
                    .find(crossing.account_id)
                    .is_none_or(|owner| owner.package_name != crossing.package)
            {
                return Err("Realm does not own this Package Account".into());
            }
            super::transfer::idc_native_transfer_moved(
                ctx,
                crossing.target,
                crossing.id,
                crossing.guid,
                crossing.account_id,
                0,
                crossing.revision,
            )?;
            if ctx
                .db
                .game_character_directory()
                .guid()
                .find(crossing.guid)
                .is_none_or(|entry| {
                    entry.world != crossing.target || entry.account_id != crossing.account_id
                })
            {
                return Err("Realm has not accepted the Package destination".into());
            }
        }
        Message::Release(crossing) => {
            require_source(ctx, &crossing)?;
            if ctx
                .db
                .game_package_arrival()
                .id()
                .find(crossing.id)
                .is_none()
                && ctx
                    .db
                    .game_transfer_in()
                    .transfer_id()
                    .find(crossing.id)
                    .is_none()
            {
                return Ok(());
            }
            let arrival = ctx
                .db
                .game_package_arrival()
                .id()
                .find(crossing.id)
                .filter(|a| a.source == ctx.sender() && a.crossing == crossing)
                .ok_or("Package arrival does not match release")?;
            let receipt = ctx
                .db
                .game_transfer_in()
                .transfer_id()
                .find(crossing.id)
                .ok_or("arrival fence is missing")?;
            if receipt.character_guid != crossing.guid {
                return Err("arrival fence belongs to another Character".into());
            }
            transfer::apply_release(&mut CtxShard { ctx }, crossing.id)?;
            super::realm_party::restore(ctx, crossing.guid);
            crate::actor::restore_sessionless_body(ctx, crossing.guid)
                .ok_or("arriving Package Character is missing")?;
            directory::changed(ctx, crossing.account_id, crossing.guid, true);
            ctx.db.game_package_arrival().id().delete(arrival.id);
        }
    }
    Ok(())
}

#[reducer]
pub fn idc_package_relocation(ctx: &ReducerContext, message: Vec<u8>) -> Result<(), String> {
    if !is_peer(ctx, ctx.sender()) {
        return Err("caller is not a Peer Shard".into());
    }
    apply(ctx, bsatn::from_slice(&message).map_err(|e| e.to_string())?)
}

// An Import that never committed on its target may abort; Moved and Release follow a committed
// Import, so they resend until they land. A rule that cannot complete logs an error and keeps the
// Escrow and the Pending request for the Operator.
pub(super) fn answered(ctx: &ReducerContext, message: Message, outcome: Outcome) -> Answer {
    match (message, outcome) {
        (_, Outcome::Undelivered(_))
        | (Message::Moved(_) | Message::Release(_), Outcome::Refused(_) | Outcome::Abandoned(_)) => {
            return Answer::Resend
        }
        (Message::Import(import), Outcome::Refused(reason)) => {
            refuse_import(ctx, &import.crossing, reason);
        }
        (Message::Import(import), Outcome::Abandoned(abandonment)) => {
            let reason = abandonment.reason("the destination never ran the import");
            refuse_import(ctx, &import.crossing, reason);
        }
        (Message::Import(import), Outcome::Accepted) => {
            #[cfg(feature = "package_test_fixture")]
            if super::transfer::has_fault(ctx, super::transfer::TransferFault::LoseResult) {
                spacetimedb::log::warn!(
                    "Package relocation {} result dropped by a test fault",
                    import.crossing.id
                );
                return Answer::Settled;
            }
            roll_forward(ctx, import.crossing)
        }
        (Message::Moved(crossing), Outcome::Accepted) => {
            send(ctx, crossing.target, Message::Release(crossing));
        }
        (Message::Release(crossing), Outcome::Accepted) => {
            finish(ctx, crossing.id, Relocation::Arrived(crossing.target));
        }
    }
    Answer::Settled
}

fn roll_forward(ctx: &ReducerContext, crossing: Crossing) {
    let id = crossing.id;
    match transfer::apply_confirm(&mut CtxShard { ctx }, id)
        .and_then(|()| transfer::apply_finish_step(&mut CtxShard { ctx }, id))
    {
        Ok(()) => send(ctx, crossing.realm, Message::Moved(crossing)),
        Err(error) => spacetimedb::log::error!(
            "Package relocation {id} was imported but its source cannot confirm: {error}"
        ),
    }
}

/// Settles a relocation by its target's answer to `operator_resolve_transfer`, with the crossing
/// its Import carried: the target's arrival compares every field of the Release with it.
pub(super) fn resolved(ctx: &ReducerContext, crossing: Crossing, held: bool) {
    if held {
        roll_forward(ctx, crossing);
    } else {
        refuse_import(ctx, &crossing, "the destination never imported it".into());
    }
}

/// The Shard relocation `id` arrived from, while its body waits for the release.
pub(super) fn arrival_source(ctx: &ReducerContext, id: u64) -> Option<Identity> {
    ctx.db
        .game_package_arrival()
        .id()
        .find(id)
        .map(|arrival| arrival.source)
}

/// Whether an Import of relocation `id` may still run on its target: queued, or waiting to resend.
pub(super) fn import_pending(ctx: &ReducerContext, id: u64) -> bool {
    unsettled_steps(ctx)
        .into_iter()
        .any(|(_, message)| matches!(message, Message::Import(import) if import.crossing.id == id))
}

fn refuse_import(ctx: &ReducerContext, crossing: &Crossing, reason: String) {
    if ctx.db.game_character().guid().find(crossing.guid).is_none() {
        spacetimedb::log::error!(
            "Package relocation {} keeps its Escrow: its Character {} is missing",
            crossing.id,
            crossing.guid
        );
        return;
    }
    if let Err(error) = transfer::apply_abort(&mut CtxShard { ctx }, crossing.id) {
        spacetimedb::log::error!(
            "Package relocation {} keeps its Escrow: {error}",
            crossing.id
        );
        return;
    }
    if crate::actor::restore_sessionless_body(ctx, crossing.guid).is_none() {
        spacetimedb::log::error!(
            "Package relocation {} was refused, but its Character {} has no body",
            crossing.id,
            crossing.guid
        );
    }
    finish(ctx, crossing.id, Relocation::Refused(reason));
}

#[reducer(on_result(game_package_relocation_delivery))]
pub fn package_relocation_answered(
    ctx: &ReducerContext,
    call: RelocationDelivery,
    result: Result<(), String>,
) {
    if crate::peer::require_host_result(ctx).is_err() {
        return;
    }
    peer_call::answered_before_channel::<Message>(ctx, call.database.0, call.message, result);
}

#[reducer]
pub fn retry_package_relocation(ctx: &ReducerContext, retry: RelocationRetry) {
    if crate::time::scheduler_authorized(ctx) {
        peer_call::resend_before_channel::<Message>(ctx, retry.call.database.0, retry.call.message);
    }
}

/// Counts the Package relocation messages that address `shard` or name it as the destination World
/// Shard: Peer Calls of kind 13 and kind 3 not yet settled, and rows of the outbox from before the
/// channel.
pub(crate) fn pending_toward(ctx: &ReducerContext, shard: Identity) -> usize {
    unsettled_steps(ctx)
        .into_iter()
        .filter(|(database, message)| {
            let (Message::Import(Import { crossing, .. })
            | Message::Moved(crossing)
            | Message::Release(crossing)) = message;
            *database == shard || crossing.target == shard
        })
        .count()
}

/// Counts the Package relocation arrivals from `shard` whose release has not arrived.
pub(crate) fn arriving_from(ctx: &ReducerContext, shard: Identity) -> usize {
    ctx.db
        .game_package_arrival()
        .iter()
        .filter(|arrival| arrival.source == shard)
        .count()
}

pub(crate) fn require_settled(ctx: &ReducerContext, package: &str) -> Result<(), String> {
    let ident = crate::package_teardown::ident(package);
    if ctx.db.game_package_relocation().iter().any(|r| {
        crate::package_teardown::ident(&r.package_name) == ident && r.result == Relocation::Pending
    }) {
        return Err("Package relocation is pending; wait before teardown".into());
    }
    Ok(())
}

pub(crate) fn clear_results(ctx: &ReducerContext, package: &str) {
    let rows = ctx.db.game_package_relocation();
    let ident = crate::package_teardown::ident(package);
    let ids: Vec<_> = rows
        .iter()
        .filter(|r| crate::package_teardown::ident(&r.package_name) == ident)
        .map(|r| r.id)
        .collect();
    for id in ids {
        rows.id().delete(id);
    }
}

/// Queues a Package relocation release addressed to `database` for a crossing toward `target`,
/// which a test makes refuse it.
#[cfg(feature = "debug_reducers")]
#[reducer]
pub fn debug_queue_package_relocation_release(
    ctx: &ReducerContext,
    database: Identity,
    target: Identity,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    send(
        ctx,
        database,
        Message::Release(fixture_crossing(ctx, 0, target)),
    );
    Ok(())
}

/// Records a Package relocation from `source` whose release has not arrived.
#[cfg(feature = "debug_reducers")]
#[reducer]
pub fn debug_insert_package_arrival(
    ctx: &ReducerContext,
    source: Identity,
    id: u64,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    ctx.db.game_package_arrival().insert(PackageArrival {
        id,
        crossing: fixture_crossing(ctx, id, ctx.database_identity()),
        source,
    });
    Ok(())
}

#[cfg(feature = "debug_reducers")]
fn fixture_crossing(ctx: &ReducerContext, id: u64, target: Identity) -> Crossing {
    Crossing {
        id,
        guid: 0,
        account_id: 0,
        package: "fixture.relocation".into(),
        realm: ctx.database_identity(),
        target,
        revision: 0,
    }
}

#[cfg(feature = "debug_reducers")]
#[reducer]
pub fn debug_request_package_relocation(
    ctx: &ReducerContext,
    package: String,
    guid: u64,
    trigger: u32,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    crate::package::request_relocation(ctx, &package, guid, trigger).map(|_| ())
}

#[cfg(feature = "debug_reducers")]
#[reducer]
pub fn debug_take_package_relocation(
    ctx: &ReducerContext,
    package: String,
    id: u64,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let result = crate::package::take_relocation_result(ctx, &package, id)?;
    spacetimedb::log::info!("Package relocation {id}: {result:?}");
    Ok(())
}

/// Starts a relocation of `guid` toward `target` without its AreaTrigger, consent or map Gates.
#[cfg(feature = "package_test_fixture")]
#[reducer]
pub fn debug_begin_package_relocation(
    ctx: &ReducerContext,
    target: Identity,
    guid: u64,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let character =
        crate::helpers::character_by_guid(ctx, guid).ok_or("Character is unavailable")?;
    let owner = ctx
        .db
        .game_package_account()
        .account_id()
        .find(character.account_id)
        .ok_or("Character is not owned by a Package")?;
    let id = *crate::auth::reserve_guids(ctx, 1, u64::MAX)?.start();
    let request = ctx.db.game_package_relocation().insert(PackageRelocation {
        id,
        package_name: owner.package_name,
        guid,
        trigger: 0,
        authority: 0,
        destination: Destination {
            map_id: 1,
            instance_id: 0,
            x: 0.0,
            y: 0.0,
            z: 0.0,
            o: 0.0,
        },
        result: Relocation::Pending,
    });
    begin(ctx, request, target, 0)
}
