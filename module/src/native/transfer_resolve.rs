//! Settles a Transfer whose source holds an Escrow that no message will settle, by asking its
//! target. See `docs/character-transfer.md#a-stuck-transfer`.

use spacetimedb::{reducer, Identity, ReducerContext, SpacetimeType, Table};

use super::peer_call::{self, Answer, Outcome};
use super::transfer::{
    game_native_transfer, game_transfer_departure, game_transfer_refusal, DeparturePassenger,
    TransferRefusal,
};
use crate::game_character;
use crate::peer::{is_peer, realm_shard};
use crate::remote_bindings::peer as remote;
use crate::transfer::{game_transfer_in, game_transfer_out};

#[derive(SpacetimeType)]
pub(super) enum Message {
    /// Source to target: whether the target holds the Character of this Transfer.
    Ask(Question),
    /// Target to source. `held: false` means the target never imported it and never will.
    Answer(Reply),
}

#[derive(SpacetimeType)]
pub(super) struct Question {
    transfer_id: u64,
    guid: u64,
}

#[derive(SpacetimeType)]
pub(super) struct Reply {
    transfer_id: u64,
    held: bool,
}

impl peer_call::Call for Message {
    const KIND: peer_call::CallKind = peer_call::CallKind::TransferResolve;

    fn subject(&self) -> String {
        match self {
            Self::Ask(question) => format!(
                "question about Transfer {} of Character {}",
                question.transfer_id, question.guid
            ),
            Self::Answer(reply) => {
                format!("answer {} about Transfer {}", reply.held, reply.transfer_id)
            }
        }
    }
}

/// Asks the target of Transfer `transfer_id` whether it imported the Character, and settles the
/// source's Escrow by the answer. Read `docs/character-transfer.md#a-stuck-transfer` first.
#[reducer]
pub fn operator_resolve_transfer(ctx: &ReducerContext, transfer_id: u64) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    ctx.db
        .game_transfer_out()
        .transfer_id()
        .find(transfer_id)
        .filter(|escrow| escrow.cross_database)
        .ok_or("this Shard holds no cross-Shard Escrow for that Transfer")?;
    let departure = ctx
        .db
        .game_transfer_departure()
        .transfer_id()
        .find(transfer_id)
        .ok_or("this Transfer has no departure record; settle it by hand")?;
    if unsettled(ctx, transfer_id) {
        return Err("a message of this Transfer may still run on its target; wait for it".into());
    }
    if !is_peer(ctx, departure.target) {
        return Err("the Transfer's target is not a Peer Shard".into());
    }
    peer_call::send(
        ctx,
        departure.target,
        &Message::Ask(Question {
            transfer_id,
            guid: departure.character_guid,
        }),
    );
    Ok(())
}

fn unsettled(ctx: &ReducerContext, transfer_id: u64) -> bool {
    ctx.db
        .game_native_transfer()
        .iter()
        .any(|call| call.transfer_id == transfer_id)
        || super::package_relocation::import_pending(ctx, transfer_id)
        || peer_call::unsettled::<Message>(ctx)
            .into_iter()
            .any(|(_, message)| matches!(message, Message::Ask(question) if question.transfer_id == transfer_id))
}

pub(super) fn apply(ctx: &ReducerContext, message: Message) -> Result<(), String> {
    match message {
        Message::Ask(Question { transfer_id, guid }) => {
            let held = held(ctx, transfer_id, guid)?;
            peer_call::send(
                ctx,
                ctx.sender(),
                &Message::Answer(Reply { transfer_id, held }),
            );
        }
        Message::Answer(Reply { transfer_id, held }) => settle(ctx, transfer_id, held)?,
    }
    Ok(())
}

// A "never" commits with its refusal mark, so no later Import of the Transfer can make it false.
fn held(ctx: &ReducerContext, transfer_id: u64, guid: u64) -> Result<bool, String> {
    if ctx
        .db
        .game_transfer_refusal()
        .transfer_id()
        .find(transfer_id)
        .is_some()
    {
        return Ok(false);
    }
    if let Some(arrival) = ctx.db.game_transfer_in().transfer_id().find(transfer_id) {
        if arrival.character_guid != guid {
            return Err(format!(
                "Transfer {transfer_id} arrived here with Character {}, not {guid}",
                arrival.character_guid
            ));
        }
        return Ok(true);
    }
    if ctx.db.game_character().guid().find(guid).is_some() {
        return Err(format!(
            "this Shard holds Character {guid} outside Transfer {transfer_id}; settle it by hand"
        ));
    }
    ctx.db.game_transfer_refusal().insert(TransferRefusal {
        transfer_id,
        source: ctx.sender(),
        character_guid: guid,
    });
    Ok(false)
}

fn settle(ctx: &ReducerContext, transfer_id: u64, held: bool) -> Result<(), String> {
    let departures = ctx.db.game_transfer_departure();
    let Some(departure) = departures.transfer_id().find(transfer_id) else {
        return Ok(());
    };
    if departure.target != ctx.sender() {
        return Err(format!(
            "only Transfer {transfer_id}'s target answers for it"
        ));
    }
    if ctx
        .db
        .game_transfer_out()
        .transfer_id()
        .find(transfer_id)
        .is_none()
    {
        departures.transfer_id().delete(transfer_id);
        return Ok(());
    }
    let guid = departure.character_guid;
    match (departure.passenger, held) {
        (DeparturePassenger::WorldSession(session), true) => {
            let realm = realm_shard(ctx).ok_or("this World Shard has no Realm Shard")?;
            super::transfer::roll_forward(
                ctx,
                transfer_id,
                guid,
                remote::Identity(realm),
                remote::Identity(departure.target),
                session.connection,
                super::directory::revision(ctx),
            );
        }
        (DeparturePassenger::WorldSession(session), false) => {
            super::transfer::abort(ctx, transfer_id, guid, session.origin, session.connection);
        }
        (DeparturePassenger::Package, held) => {
            super::package_relocation::resolved(ctx, transfer_id, departure.target, held);
        }
    }
    spacetimedb::log::warn!(
        "Transfer {transfer_id} of Character {guid} resolved: its target {}",
        if held {
            "holds it"
        } else {
            "never imported it"
        }
    );
    Ok(())
}

// A question that never ran can be asked again; an answer that never ran is asked for again.
pub(super) fn answered(target: Identity, message: Message, outcome: Outcome) -> Answer {
    match outcome {
        Outcome::Undelivered(_) => Answer::Resend,
        Outcome::Accepted => Answer::Settled,
        Outcome::Refused(reason) => {
            spacetimedb::log::error!(
                "{} to {target} refused: {reason}",
                peer_call::Call::subject(&message)
            );
            Answer::Settled
        }
        Outcome::Abandoned(_) => Answer::Settled,
    }
}
