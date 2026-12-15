use lyracore_protocol::messages::{
    vanilla::{
        opcodes::{ClientOpcodeMessage, ServerOpcodeMessage},
        PetitionResult, MSG_PETITION_RENAME,
    },
    Guid,
};
use lyracore_shared::{
    faction::team_for_race,
    guild::{GuildRefusal, GUILD_CHARTER_ENTRY},
};
use spacetimedb::{
    reducer, sats::bsatn, table, ConnectionId, Identity, ReducerContext, ScheduleAt, SpacetimeType,
    Table, TimeDuration,
};

use super::{
    guild::Actor,
    peer_call::{self, Answer as CallAnswer, Outcome},
    petition as wire, realm_guild,
    realm_guild::{game_guild_character, game_realm_guild_command},
    NativeWorldConnection, Rollback,
};
use crate::game_item_instance;
use crate::guild::{
    self,
    fee::{
        self, GuildCharterPurchase, GuildEmblem, GuildEmblemPurchase, GuildFeeRequest, GuildPayment,
    },
    petition::{
        self, game_guild_petition, GuildPetition, GuildPetitionOffer, GuildPetitionRename,
        GuildPetitionSign, GuildPetitionSignature,
    },
    GuildOp,
};

// In the outbox from before Peer Calls, opcode one carries a guild transaction step instead of
// client packet bytes.
pub(super) const TRANSACTION: u32 = 1;
const ABSENT: &str = "guild charter has no Realm petition";

#[derive(SpacetimeType)]
pub enum Operation {
    Payment(GuildPayment),
    TurnIn(u64),
    Close(u64),
    Verify(u64),
    // Retired and refused; `game_guild_transaction.operation` stores variants by position.
    Import(GuildPetitionImport),
    Reconcile(Vec<u64>),
}

impl Operation {
    fn charter(&self) -> Option<u64> {
        match self {
            Self::Payment(GuildPayment::Charter(terms)) => Some(terms.charter_item_guid),
            Self::TurnIn(charter) | Self::Close(charter) | Self::Verify(charter) => Some(*charter),
            Self::Import(state) => Some(state.petition.charter_item_guid),
            Self::Payment(GuildPayment::Emblem(_)) | Self::Reconcile(_) => None,
        }
    }
    // The copy a call carries; an Import is retired and never sent.
    fn copy(&self) -> Option<Self> {
        Some(match self {
            Self::Payment(payment) => Self::Payment(payment.clone()),
            Self::TurnIn(charter) => Self::TurnIn(*charter),
            Self::Close(charter) => Self::Close(*charter),
            Self::Verify(charter) => Self::Verify(*charter),
            Self::Import(_) => return None,
            Self::Reconcile(items) => Self::Reconcile(items.clone()),
        })
    }

    pub(super) fn background(&self) -> bool {
        matches!(
            self,
            Self::Close(_) | Self::Verify(_) | Self::Import(_) | Self::Reconcile(_)
        )
    }
}

/// `call_id` is the id its kind 8 call carries, or, from before Peer Calls, its outbox row's id.
#[table(accessor = game_guild_transaction)]
pub struct GuildTransaction {
    #[primary_key]
    pub guid: u64,
    pub call_id: u64,
    pub operation: Operation,
    pub copper: u32,
    pub outcome: Option<Result<(), String>>,
}

#[table(accessor = game_guild_transaction_retry, scheduled(retry_guild_transaction))]
pub struct GuildTransactionRetry {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub scheduled_at: ScheduleAt,
    pub guid: u64,
}

crate::outside_table_catalog!(game_guild_transaction, game_guild_transaction_retry);
crate::virtual_clock_exempt!(game_guild_transaction_retry);

pub(crate) fn pending(ctx: &ReducerContext, guid: u64) -> bool {
    ctx.db.game_guild_transaction().guid().find(guid).is_some()
}

/// Whether a charter or emblem payment or a charter turn-in awaits its Realm result.
pub(crate) fn payment_pending(ctx: &ReducerContext, guid: u64) -> bool {
    ctx.db
        .game_guild_transaction()
        .guid()
        .find(guid)
        .is_some_and(|row| !row.operation.background())
}

fn start(ctx: &ReducerContext, guid: u64, operation: Operation, copper: u32) -> Result<(), String> {
    if pending(ctx, guid) {
        return Err("guild transaction is settling".into());
    }
    let verify = matches!(operation, Operation::Verify(_));
    // A Character holds one transaction at a time, so the time it starts names it.
    let id = if verify {
        0
    } else {
        ctx.timestamp.to_micros_since_unix_epoch() as u64
    };
    realm_guild::send(
        ctx,
        &realm_guild::Message::Transaction(realm_guild::TransactionCall {
            facts: realm_guild::command_facts(ctx, guid)?,
            id,
            operation: operation
                .copy()
                .ok_or("legacy petition import is retired")?,
        }),
    )?;
    if !verify {
        ctx.db.game_guild_transaction().insert(GuildTransaction {
            guid,
            call_id: id,
            operation,
            copper,
            outcome: None,
        });
    }
    Ok(())
}

pub(super) fn receive(
    ctx: &ReducerContext,
    connection: &NativeWorldConnection,
    guid: u64,
    message: ClientOpcodeMessage,
) -> Result<(), Rollback> {
    if pending(ctx, guid)
        || realm_guild::has_local_guilds(ctx)
        || ctx
            .db
            .game_guild_petition()
            .owner_guid()
            .find(guid)
            .is_some()
    {
        return Err(Rollback::reply(
            realm_guild::unavailable(),
            "guild transaction is pending or this World Shard holds guild state from before its Shard role",
        ));
    }
    use ClientOpcodeMessage as C;
    match message {
        C::MSG_SAVE_GUILD_EMBLEM(request) => {
            let result = fee::prepare(
                ctx,
                guid,
                GuildFeeRequest::Emblem(GuildEmblemPurchase {
                    npc_guid: request.vendor.guid(),
                    emblem: GuildEmblem {
                        emblem_style: request.emblem_style,
                        emblem_color: request.emblem_color,
                        border_style: request.border_style,
                        border_color: request.border_color,
                        background_color: request.background_color,
                    },
                }),
            );
            if let Some((payment, copper)) =
                wire::fee_result(ctx, connection.connection_id, result, &|refusal| {
                    Some(wire::emblem_refusal(refusal))
                })?
            {
                start(ctx, guid, Operation::Payment(payment), copper)?;
            }
        }
        C::CMSG_PETITION_BUY(request) => {
            let npc = request.npc.guid();
            let name = request.name;
            let result = fee::prepare(
                ctx,
                guid,
                GuildFeeRequest::Charter(GuildCharterPurchase {
                    npc_guid: npc,
                    name: name.clone(),
                }),
            );
            if let Some((payment, copper)) =
                wire::fee_result(ctx, connection.connection_id, result, &|refusal| {
                    wire::purchase_refusal(refusal, npc, &name)
                })?
            {
                start(ctx, guid, Operation::Payment(payment), copper)?;
            }
        }
        C::CMSG_TURN_IN_PETITION(request) => {
            let charter = request.petition.guid();
            if petition::holds_charter(ctx, guid, charter) {
                start(ctx, guid, Operation::TurnIn(charter), 0)?;
            }
        }
        mut message => {
            match &mut message {
                C::CMSG_PETITION_SHOW_SIGNATURES(request)
                    if !petition::holds_charter(ctx, guid, request.item.guid()) =>
                {
                    return Ok(())
                }
                C::MSG_PETITION_RENAME(request)
                    if !petition::holds_charter(ctx, guid, request.petition.guid()) =>
                {
                    return Ok(())
                }
                C::CMSG_OFFER_PETITION(request) => {
                    if super::available_entity(ctx, request.target.guid()).is_err() {
                        return Ok(());
                    }
                    // Only World can verify possession. A zero item requests target checks
                    // alone, so a stale Realm petition can never authorize a missing item.
                    if !petition::holds_charter(ctx, guid, request.petition.guid()) {
                        request.petition = Guid::new(0);
                    }
                }
                _ => {}
            }
            realm_guild::submit(ctx, connection.connection_id, guid, &message)?;
        }
    }
    Ok(())
}

pub(super) fn apply(
    ctx: &ReducerContext,
    actor: &Actor,
    operation: Operation,
) -> Result<Option<ServerOpcodeMessage>, Rollback> {
    match operation {
        Operation::Payment(payment) => {
            if let GuildPayment::Charter(terms) = &payment {
                if terms.payer_name != actor.name
                    || terms.payer_team != actor.team
                    || terms.charter_item_guid == 0
                {
                    return Err("charter payer facts differ from the World Session".into());
                }
            }
            fee::accept(ctx, actor.guid, &payment).map_err(|refusal| {
                wire::refused(refusal.as_tag().into(), &|refusal| match &payment {
                    GuildPayment::Emblem(_) => Some(wire::emblem_refusal(refusal)),
                    GuildPayment::Charter(terms) => wire::purchase_refusal(refusal, 0, &terms.name),
                })
            })?;
            if matches!(payment, GuildPayment::Emblem(_)) {
                let packets = wire::emblem_saved(ctx, actor.guid)?
                    .into_iter()
                    .map(super::bounded)
                    .map(|packet| (packet.opcode, packet.body))
                    .collect();
                realm_guild::deliver(ctx, actor.guid, packets, None);
            }
            Ok(None)
        }
        Operation::TurnIn(charter) => {
            let name = wire::view(ctx, charter).map_or(String::new(), |petition| petition.name);
            guild::apply_op(
                ctx,
                actor.guid,
                actor.account_id,
                GuildOp::TurnInPetition {
                    charter_item_guid: charter,
                },
            )
            .map_err(|refusal| {
                wire::refused(refusal.as_tag().into(), &|refusal| match refusal {
                    GuildRefusal::AlreadyInGuild => {
                        Some(wire::turn_in_result(PetitionResult::AlreadyInGuild))
                    }
                    GuildRefusal::NeedMoreSignatures => {
                        Some(wire::turn_in_result(PetitionResult::NeedMore))
                    }
                    GuildRefusal::NameExists => wire::name_refusal(refusal, &name),
                    _ => None,
                })
            })?;
            Ok(Some(wire::turn_in_result(PetitionResult::Ok)))
        }
        // A charter whose Petition another Character owns closes nothing, as Verify finds nothing;
        // `petition::close` would refuse it for good.
        Operation::Close(charter) => {
            if let Some(row) = ctx
                .db
                .game_guild_petition()
                .charter_item_guid()
                .find(charter)
                .filter(|row| row.owner_guid == actor.guid)
            {
                petition::close(ctx, actor.guid, row.petition_id)
                    .map_err(|error| error.as_tag().to_string())?;
            }
            Ok(None)
        }
        Operation::Verify(charter) => {
            let row = ctx
                .db
                .game_guild_petition()
                .charter_item_guid()
                .find(charter)
                .filter(|row| row.owner_guid == actor.guid)
                .ok_or(ABSENT)?;
            super::petition::charter_opened(ctx, &row);
            Ok(None)
        }
        Operation::Import(_) => Err("legacy petition import is retired".into()),
        Operation::Reconcile(items) => {
            if let Some(row) = ctx.db.game_guild_petition().owner_guid().find(actor.guid) {
                if items.contains(&row.charter_item_guid) {
                    super::petition::charter_opened(ctx, &row);
                } else {
                    petition::close(ctx, actor.guid, row.petition_id)
                        .map_err(|error| error.as_tag().to_string())?;
                }
            }
            Ok(None)
        }
    }
}

// A step that was not Accepted committed nothing on the Realm Shard, so it settles as refused: a
// Payment (a charter or an emblem) refunds and a refused charter purchase deletes its charter; a
// TurnIn keeps its charter. A Refused or Undelivered Close or Reconcile resends while the Realm Shard
// is a Peer Shard; an abandoned one settles.
pub(super) fn answered(
    ctx: &ReducerContext,
    target: Identity,
    call: realm_guild::TransactionCall,
    outcome: Outcome,
) -> CallAnswer {
    let result = match outcome {
        Outcome::Accepted => Ok(()),
        Outcome::Refused(reason) | Outcome::Undelivered(reason) => {
            if matches!(
                call.operation,
                Operation::Close(_) | Operation::Reconcile(_)
            ) && crate::peer::realm_shard(ctx) == Some(target)
                && crate::peer::is_peer(ctx, target)
            {
                return CallAnswer::Resend;
            }
            Err(reason)
        }
        Outcome::Abandoned(abandonment) => Err(abandonment.reason("not a Peer Shard")),
    };
    let character = &call.facts.character;
    finish(
        ctx,
        character.guid,
        character.connection,
        call.id,
        call.operation,
        result,
    );
    CallAnswer::Settled
}

/// Settles a result of the outbox from before Peer Calls as a kind 8 call whose id is the outbox
/// row's, which the transaction stored.
pub(super) fn answered_before_calls(
    ctx: &ReducerContext,
    call: &realm_guild::RealmGuildCommand,
    facts: realm_guild::Facts,
    result: Result<(), String>,
) {
    let operation = match peer_call::decode::<Operation>(&call.body) {
        Ok(operation) => operation,
        Err(error) => {
            spacetimedb::log::error!("guild transaction call {} is unreadable: {error}", call.id);
            return;
        }
    };
    let message = realm_guild::Message::Transaction(realm_guild::TransactionCall {
        facts,
        id: call.id,
        operation,
    });
    peer_call::answered_before_channel::<realm_guild::Message>(
        ctx,
        call.database.0,
        bsatn::to_vec(&message).expect("guild transaction encodes"),
        result,
    );
}

fn finish(
    ctx: &ReducerContext,
    guid: u64,
    connection: u128,
    id: u64,
    operation: Operation,
    result: Result<(), String>,
) {
    if let Operation::Verify(charter) = operation {
        if result.as_ref().is_err_and(|error| error == ABSENT)
            && petition::holds_charter(ctx, guid, charter)
            && !pending(ctx, guid)
            && !crate::transfer::is_in_transit(ctx, guid)
        {
            crate::ItemInstance::delete(ctx, charter);
        }
        return;
    }
    let table = ctx.db.game_guild_transaction();
    let Some(mut row) = table
        .guid()
        .find(guid)
        .filter(|row| row.call_id == id && row.outcome.is_none())
    else {
        return;
    };
    if let Err(error) = &result {
        let connection = ConnectionId::from_u128(connection);
        if super::rollback::connection_holds(ctx, connection, guid) {
            super::rollback::replay_refusal(ctx, connection, error, realm_guild::unavailable());
        }
    }
    row.outcome = Some(result);
    table.guid().update(row);
    settle(ctx, guid);
}

fn settle(ctx: &ReducerContext, guid: u64) {
    let table = ctx.db.game_guild_transaction();
    let Some(mut row) = table.guid().find(guid) else {
        return;
    };
    let Some(result) = &row.outcome else { return };
    let accepted = result.is_ok();
    if !accepted && row.copper != 0 {
        row.copper = crate::helpers::credit_purse(ctx, guid, row.copper);
        if row.copper != 0 {
            table.guid().update(row);
            retry_later(ctx, guid);
            return;
        }
    }
    let charter = row.operation.charter();
    if let Some(charter) = charter {
        let consume = matches!(row.operation, Operation::TurnIn(_)) && accepted
            || matches!(row.operation, Operation::Payment(GuildPayment::Charter(_))) && !accepted;
        if consume && petition::holds_charter(ctx, guid, charter) {
            crate::ItemInstance::delete(ctx, charter);
        }
    }
    table.guid().delete(guid);
    if let Operation::Reconcile(items) = row.operation {
        if charter_items(ctx, guid) != items {
            reconcile(ctx, guid);
        } else {
            for charter in items {
                if let Err(error) = start(ctx, guid, Operation::Verify(charter), 0) {
                    spacetimedb::log::error!(
                        "guild charter {charter} verification could not start: {error}"
                    );
                }
            }
        }
    } else {
        reconcile(ctx, guid);
    }
    crate::ghost::payment_settled(ctx, guid);
}

fn retry_later(ctx: &ReducerContext, guid: u64) {
    ctx.db
        .game_guild_transaction_retry()
        .insert(GuildTransactionRetry {
            id: 0,
            scheduled_at: ScheduleAt::Time(ctx.timestamp + TimeDuration::from_micros(1_000_000)),
            guid,
        });
}

// Retries a refund into a full purse. A refused Close or Reconcile row from before Peer Calls goes
// again as a kind 8 call.
#[reducer]
pub fn retry_guild_transaction(ctx: &ReducerContext, retry: GuildTransactionRetry) {
    if !crate::time::scheduler_authorized(ctx) {
        return;
    }
    let Some(mut row) = ctx.db.game_guild_transaction().guid().find(retry.guid) else {
        return;
    };
    if row.outcome.as_ref().is_some_and(Result::is_err)
        && matches!(row.operation, Operation::Close(_) | Operation::Reconcile(_))
    {
        let sent = realm_guild::command_facts(ctx, row.guid).and_then(|facts| {
            realm_guild::send(
                ctx,
                &realm_guild::Message::Transaction(realm_guild::TransactionCall {
                    facts,
                    id: row.call_id,
                    operation: row.operation.copy().expect("a Close or Reconcile copies"),
                }),
            )
        });
        match sent {
            Ok(()) => {
                row.outcome = None;
                ctx.db.game_guild_transaction().guid().update(row);
            }
            Err(error) => {
                spacetimedb::log::error!(
                    "guild transaction {} of Character {} is given up: {error}",
                    row.call_id,
                    row.guid
                );
                ctx.db.game_guild_transaction().guid().delete(row.guid);
            }
        }
    } else {
        settle(ctx, retry.guid);
    }
}

/// Guild work that removing `shard` would strand: on a World Shard, every transaction waiting on
/// `shard` as its Realm Shard; on any Shard, kind 8 calls and outbox rows from before them to it.
pub(crate) fn pending_toward(ctx: &ReducerContext, shard: Identity) -> usize {
    let transactions = if crate::peer::realm_shard(ctx) == Some(shard) {
        ctx.db
            .game_guild_transaction()
            .iter()
            .filter(|row| row.outcome.is_none())
            .count()
    } else {
        0
    };
    let calls = peer_call::unsettled::<realm_guild::Message>(ctx)
        .into_iter()
        .filter(|(target, _)| *target == shard)
        .count();
    let before_calls = ctx
        .db
        .game_realm_guild_command()
        .iter()
        .filter(|row| row.database.0 == shard)
        .count();
    transactions + calls + before_calls
}

pub(crate) fn item_removed(ctx: &ReducerContext, item: &crate::ItemInstance) {
    if super::has_world_session(ctx, item.owner_guid) {
        charter_discarded(ctx, item.owner_guid, item);
    }
}

/// Starts the Close of a charter `owner` lost; a pending transaction reconciles it instead.
pub(crate) fn charter_discarded(ctx: &ReducerContext, owner: u64, item: &crate::ItemInstance) {
    if item.entry != GUILD_CHARTER_ENTRY
        || crate::peer::realm_shard(ctx).is_none()
        || pending(ctx, owner)
        || crate::transfer::is_in_transit(ctx, owner)
    {
        return;
    }
    if let Err(error) = start(ctx, owner, Operation::Close(item.guid), 0) {
        spacetimedb::log::error!(
            "guild charter {} cleanup could not start: {error}",
            item.guid
        );
    }
}

fn charter_items(ctx: &ReducerContext, guid: u64) -> Vec<u64> {
    let mut items: Vec<_> = ctx
        .db
        .game_item_instance()
        .by_owner_guid()
        .filter(guid)
        .filter(|item| item.entry == GUILD_CHARTER_ENTRY)
        .map(|item| item.guid)
        .chain(
            crate::items::buyback_entries(ctx, guid)
                .into_iter()
                .filter(|row| row.item.entry == GUILD_CHARTER_ENTRY)
                .map(|row| row.item_guid),
        )
        .collect();
    items.sort_unstable();
    items
}

pub(super) fn replay(ctx: &ReducerContext, guid: u64) {
    if !charter_items(ctx, guid).is_empty() {
        reconcile(ctx, guid);
    }
}

fn reconcile(ctx: &ReducerContext, guid: u64) {
    if pending(ctx, guid)
        || ctx
            .db
            .game_guild_petition()
            .owner_guid()
            .find(guid)
            .is_some()
    {
        return;
    }
    if let Err(error) = start(ctx, guid, Operation::Reconcile(charter_items(ctx, guid)), 0) {
        spacetimedb::log::error!(
            "Character {guid} guild charter reconciliation could not start: {error}"
        );
    }
}

pub(super) fn is_request(message: &ClientOpcodeMessage) -> bool {
    use ClientOpcodeMessage as C;
    matches!(
        message,
        C::CMSG_PETITION_QUERY(_)
            | C::CMSG_PETITION_SHOW_SIGNATURES(_)
            | C::MSG_PETITION_RENAME(_)
            | C::CMSG_OFFER_PETITION(_)
            | C::CMSG_PETITION_SIGN(_)
            | C::MSG_PETITION_DECLINE(_)
    )
}

pub(super) fn request(
    ctx: &ReducerContext,
    actor: &Actor,
    message: ClientOpcodeMessage,
) -> Result<Option<ServerOpcodeMessage>, Rollback> {
    use ClientOpcodeMessage as C;
    let run = |op, reply: &dyn Fn(GuildRefusal) -> Option<ServerOpcodeMessage>| {
        guild::apply_op(ctx, actor.guid, actor.account_id, op)
            .map_err(|refusal| wire::refused(refusal.as_tag().into(), reply))
    };
    match message {
        C::CMSG_PETITION_QUERY(request) => Ok(wire::query_response(ctx, &request)),
        C::CMSG_PETITION_SHOW_SIGNATURES(request) => {
            Ok(if guild::member(ctx, actor.guid).is_none() {
                wire::view(ctx, request.item.guid()).map(|view| wire::signatures(&view))
            } else {
                None
            })
        }
        C::MSG_PETITION_RENAME(request) => {
            let charter = request.petition.guid();
            let name = request.new_name;
            run(
                GuildOp::RenamePetition(GuildPetitionRename {
                    charter_item_guid: charter,
                    name: name.clone(),
                }),
                &|refusal| wire::name_refusal(refusal, &name),
            )?;
            Ok(Some(ServerOpcodeMessage::MSG_PETITION_RENAME(Box::new(
                MSG_PETITION_RENAME {
                    petition: Guid::new(charter),
                    new_name: name,
                },
            ))))
        }
        C::CMSG_OFFER_PETITION(request) => {
            let target = ctx
                .db
                .game_guild_character()
                .guid()
                .find(request.target.guid())
                .filter(|row| super::realm_guild::counts_online(ctx, &row.facts.character))
                .ok_or_else(|| Rollback::silent("petition target is not in world"))?;
            let offer = GuildPetitionOffer {
                charter_item_guid: request.petition.guid(),
                target_guid: target.guid,
                target_team: team_for_race(target.facts.character.race),
            };
            let reply = |refusal| wire::standing_refusal(refusal, &actor.name);
            if offer.charter_item_guid == 0 {
                petition::offer_target(ctx, actor.team, &offer)
                    .map_err(|cause| wire::refused(cause.as_tag().into(), &reply))?;
            } else {
                run(GuildOp::OfferPetition(offer), &reply)?;
            }
            Ok(None)
        }
        C::CMSG_PETITION_SIGN(request) => {
            let charter = request.petition.guid();
            run(
                GuildOp::SignPetition(GuildPetitionSign {
                    charter_item_guid: charter,
                    actor_name: actor.name.clone(),
                    actor_team: actor.team,
                }),
                &|refusal| match refusal {
                    GuildRefusal::CantSignOwn => Some(wire::sign_result(
                        charter,
                        actor.guid,
                        PetitionResult::CantSignOwn,
                    )),
                    _ => wire::standing_refusal(refusal, &actor.name),
                },
            )?;
            Ok(None)
        }
        C::MSG_PETITION_DECLINE(request) => {
            run(
                GuildOp::DeclinePetition {
                    charter_item_guid: request.petition.guid(),
                },
                &|_| None,
            )?;
            Ok(None)
        }
        _ => Err("opcode is not a Realm petition request".into()),
    }
}

#[derive(SpacetimeType)]
pub struct GuildPetitionImport {
    pub petition: GuildPetition,
    pub signatures: Vec<GuildPetitionSignature>,
}

/// Charter closes from before Peer Calls, for `peer_call::fixture`.
#[cfg(feature = "package_test_fixture")]
pub(super) mod fixture_parts {
    use super::*;
    use crate::remote_bindings::peer as remote;

    /// Closes `charter` of `guid` through the outbox from before Peer Calls or, when `refused`, as
    /// a Close from before them that the Realm Shard refused and that waits to go again.
    pub(in crate::native) fn close_before_calls(
        ctx: &ReducerContext,
        guid: u64,
        charter: u64,
        refused: bool,
    ) -> Result<(), String> {
        if pending(ctx, guid) {
            return Err("guild transaction is settling".into());
        }
        let operation = Operation::Close(charter);
        let call_id = if refused {
            retry_later(ctx, guid);
            7
        } else {
            let realm = crate::peer::realm_shard(ctx).ok_or("not a World Shard")?;
            let facts = realm_guild::command_facts(ctx, guid)?;
            crate::peer::queue(
                ctx.db.game_realm_guild_command(),
                realm_guild::RealmGuildCommand {
                    id: 0,
                    database: remote::Identity(realm),
                    facts: bsatn::to_vec(&facts).expect("guild facts encode"),
                    opcode: TRANSACTION,
                    body: bsatn::to_vec(&operation).expect("guild transaction encodes"),
                },
            )
            .map_err(String::from)?
            .id
        };
        ctx.db.game_guild_transaction().insert(GuildTransaction {
            guid,
            call_id,
            operation,
            copper: 0,
            outcome: refused.then(|| Err("Realm Shard refused the Close".into())),
        });
        Ok(())
    }
}
