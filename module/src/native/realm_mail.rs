use spacetimedb::{
    reducer, sats::bsatn, table, Identity, ReducerContext, ScheduleAt, SpacetimeType, Table,
    TimeDuration,
};

use super::directory::{self, game_character_directory, game_character_profile};
use super::peer_call::{self, Answer, Outcome};
use crate::{
    mail::{self, Mail},
    mail_text::{self, game_item_text},
    peer::{is_peer, realm_shard, require_sender, world_shard, OversizedMessage},
    remote_bindings::peer as remote,
};

#[derive(SpacetimeType)]
pub struct MailParcel {
    pub mail: Mail,
    pub text: Option<String>,
}

/// Peer Call kind 12. `Mail` is a table row, so a column added to `game_mail` needs a new kind.
#[derive(SpacetimeType)]
pub enum Message {
    /// A Mail on its way to its recipient: from a World Shard to the Realm Shard, which routes it
    /// on, or from the Realm Shard to the World Shard that holds the recipient.
    Parcel(MailParcel),
}

impl peer_call::Call for Message {
    const KIND: peer_call::CallKind = peer_call::CallKind::Mail;

    fn subject(&self) -> String {
        let Self::Parcel(parcel) = self;
        format!(
            "Mail {} to Character {}",
            parcel.mail.id, parcel.mail.recipient_guid
        )
    }
}

/// The outbox from before Peer Calls. Nothing writes it; its receiver and result reducer stay until
/// its rows drain (ADR 0010 decision 6).
#[table(accessor = game_mail_forward, outbox(remote::idc_mail_receive))]
pub struct MailForward {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    #[target]
    pub database: remote::Identity,
    pub parcel: Vec<u8>,
}

/// A parcel that waits to be routed again; it holds the Mail with its money and Item.
#[table(accessor = game_mail_forward_retry, scheduled(retry_mail_forward))]
pub struct MailForwardRetry {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub scheduled_at: ScheduleAt,
    pub parcel: Vec<u8>,
}

crate::outside_table_catalog!(game_mail_forward, game_mail_forward_retry);
crate::virtual_clock_exempt!(game_mail_forward_retry);

const FIRST_WAIT_MICROS: i64 = 1_000_000;
const LAST_WAIT_MICROS: i64 = 30_000_000;
// A parcel this Shard cannot read or send is kept and logged every minute.
const KEPT_MICROS: i64 = 60_000_000;

fn encode(parcel: &MailParcel) -> Vec<u8> {
    bsatn::to_vec(parcel).expect("Mail parcel encodes")
}

// A parcel goes only to a Peer Shard. A call to a Shard that is not one could wait in the outbox,
// out of every Operator's reach, until that Shard comes back.
fn forward(
    ctx: &ReducerContext,
    database: Identity,
    parcel: MailParcel,
) -> Result<(), OversizedMessage> {
    if !is_peer(ctx, database) {
        later(ctx, &parcel);
        return Ok(());
    }
    peer_call::try_send(ctx, database, &Message::Parcel(parcel))
}

/// How long a parcel waits before it routes again: an eighth of its Mail's age, at least 1 s and
/// at most 30 s. Every attempt takes a slot on the Peer Call lane, so a recipient that refuses for
/// minutes costs a parcel one attempt every 30 s. The Mail carries the age, so no column counts
/// attempts.
fn route_wait(age_micros: i64) -> i64 {
    (age_micros / 8).clamp(FIRST_WAIT_MICROS, LAST_WAIT_MICROS)
}

fn later(ctx: &ReducerContext, parcel: &MailParcel) {
    let age = ctx.timestamp.to_micros_since_unix_epoch()
        - parcel.mail.created_at.to_micros_since_unix_epoch();
    keep(ctx, encode(parcel), route_wait(age));
}

fn keep(ctx: &ReducerContext, parcel: Vec<u8>, wait_micros: i64) {
    ctx.db.game_mail_forward_retry().insert(MailForwardRetry {
        id: 0,
        scheduled_at: (ctx.timestamp + TimeDuration::from_micros(wait_micros)).into(),
        parcel,
    });
}

pub(crate) fn route(ctx: &ReducerContext, row: &Mail) -> bool {
    if realm_shard(ctx).is_none() && world_shard(ctx).is_none() {
        return false;
    }
    if realm_shard(ctx).is_some()
        && crate::helpers::character_by_guid(ctx, row.recipient_guid).is_some()
        && !crate::transfer::is_in_transit(ctx, row.recipient_guid)
    {
        return false;
    }
    let text = (row.item_text_id != 0)
        .then(|| ctx.db.game_item_text().id().find(row.item_text_id))
        .flatten()
        .map(|text| text.text);
    let parcel = MailParcel {
        mail: row.clone(),
        text,
    };
    let sent = match realm_shard(ctx) {
        Some(realm) => forward(ctx, realm, parcel),
        None => dispatch(ctx, parcel),
    };
    if let Err(oversized) = sent {
        spacetimedb::log::error!(
            "Mail {} to Character {} stays on this Shard until it expires: {oversized}",
            row.id,
            row.recipient_guid
        );
        return false;
    }
    mail_text::drop_letter_text(ctx, row.item_text_id);
    true
}

// A recipient deleted before its Mail arrived returns a Character's Mail and drops any other with
// what it carries, as vmangos deletes a deleted Character's Mail that no player sent.
fn dispatch(ctx: &ReducerContext, mut parcel: MailParcel) -> Result<(), OversizedMessage> {
    let recipient = parcel.mail.recipient_guid;
    if let Some(entry) = ctx.db.game_character_directory().guid().find(recipient) {
        forward(ctx, entry.world, parcel)?;
    } else if ctx
        .db
        .game_character_profile()
        .guid()
        .find(recipient)
        .is_some_and(|profile| profile.deleted)
    {
        if mail::plan_return(Some(&parcel.mail), recipient) == mail::ReturnPlan::Return {
            parcel.mail = mail::returned(parcel.mail, crate::time::now(ctx));
            dispatch(ctx, parcel)?;
        }
    } else {
        later(ctx, &parcel);
    }
    Ok(())
}

fn require_forwarder(ctx: &ReducerContext) -> Result<(), String> {
    if world_shard(ctx).is_some() {
        directory::require_world(ctx)
    } else {
        require_sender(ctx, realm_shard(ctx))
    }
}

fn receive(ctx: &ReducerContext, mut parcel: MailParcel) -> Result<(), String> {
    if world_shard(ctx).is_some() {
        dispatch(ctx, parcel)?;
        return Ok(());
    }
    let guid = parcel.mail.recipient_guid;
    if crate::helpers::character_by_guid(ctx, guid).is_none()
        || crate::transfer::is_in_transit(ctx, guid)
    {
        return Err("Mail recipient is not settled on this World Shard".into());
    }
    parcel.mail.item_text_id = match parcel.text {
        Some(text) => mail_text::import_text(ctx, text, 1)?,
        None if parcel.mail.item_text_id == 0 => 0,
        None => return Err("Mail attachment is missing its Item Text".into()),
    };
    mail::receive_letter(ctx, parcel.mail);
    Ok(())
}

pub(super) fn apply(ctx: &ReducerContext, message: Message) -> Result<(), String> {
    require_forwarder(ctx)?;
    let Message::Parcel(parcel) = message;
    receive(ctx, parcel)
}

/// Every outcome but Accepted routes the parcel again from `game_mail_forward_retry`, because its
/// recipient may have moved to another World Shard. The target committed nothing, so the parcel
/// is never in two places.
pub(super) fn answered(
    ctx: &ReducerContext,
    target: Identity,
    message: Message,
    outcome: Outcome,
) -> Answer {
    let Message::Parcel(parcel) = message;
    let reason = match outcome {
        Outcome::Accepted => return Answer::Settled,
        Outcome::Refused(reason) | Outcome::Undelivered(reason) => reason,
        Outcome::Abandoned(abandonment) => abandonment.reason("not a Peer Shard"),
    };
    spacetimedb::log::warn!("Mail {} through {target} waits: {reason}", parcel.mail.id);
    later(ctx, &parcel);
    Answer::Settled
}

#[reducer]
pub fn idc_mail_receive(ctx: &ReducerContext, parcel: Vec<u8>) -> Result<(), String> {
    require_forwarder(ctx)?;
    receive(
        ctx,
        bsatn::from_slice(&parcel).map_err(|error| error.to_string())?,
    )
}

#[reducer(on_result(game_mail_forward))]
pub fn mail_forward_answered(
    ctx: &ReducerContext,
    call: MailForward,
    result: Result<(), String>,
) -> Result<(), String> {
    crate::peer::require_host_result(ctx)?;
    mail_forward_result(ctx, call, result);
    Ok(())
}

fn mail_forward_result(ctx: &ReducerContext, call: MailForward, result: Result<(), String>) {
    if let Err(error) = result {
        spacetimedb::log::warn!("Mail delivery through {} waits: {error}", call.database.0);
        match bsatn::from_slice::<MailParcel>(&call.parcel) {
            Ok(parcel) => later(ctx, &parcel),
            Err(error) => {
                spacetimedb::log::error!("a Mail parcel cannot be read and waits: {error}");
                keep(ctx, call.parcel, KEPT_MICROS);
            }
        }
    }
}

// Never fails on a parcel: the scheduler deletes a row whose reducer fails, and with it the Mail.
#[reducer]
pub fn retry_mail_forward(ctx: &ReducerContext, retry: MailForwardRetry) -> Result<(), String> {
    if !crate::time::scheduler_authorized(ctx) {
        return Err("scheduler only".into());
    }
    let parcel: MailParcel = match bsatn::from_slice(&retry.parcel) {
        Ok(parcel) => parcel,
        Err(error) => {
            spacetimedb::log::error!("Mail parcel {} cannot be read and waits: {error}", retry.id);
            keep(ctx, retry.parcel, KEPT_MICROS);
            return Ok(());
        }
    };
    if realm_shard(ctx).is_none() && world_shard(ctx).is_none() {
        later(ctx, &parcel);
        return Ok(());
    }
    let sent = match realm_shard(ctx) {
        Some(realm) => forward(ctx, realm, parcel),
        None => dispatch(ctx, parcel),
    };
    if let Err(oversized) = sent {
        spacetimedb::log::error!(
            "Mail parcel {} cannot be sent and waits: {oversized}",
            retry.id
        );
        keep(ctx, retry.parcel, KEPT_MICROS);
    }
    Ok(())
}

/// Mail parcels that removing `shard` would strand: calls of kind 12 to it that have not settled,
/// rows of the outbox from before Peer Calls addressed to it, and parcels in
/// `game_mail_forward_retry` that would route to it now.
pub(crate) fn pending_toward(ctx: &ReducerContext, shard: Identity) -> usize {
    let calls = peer_call::unsettled::<Message>(ctx)
        .into_iter()
        .filter(|(target, _)| *target == shard)
        .count();
    let before_calls = ctx
        .db
        .game_mail_forward()
        .iter()
        .filter(|row| row.database.0 == shard)
        .count();
    calls + before_calls + waiting_toward(ctx, shard)
}

fn waiting_toward(ctx: &ReducerContext, shard: Identity) -> usize {
    let retries = ctx.db.game_mail_forward_retry();
    if let Some(realm) = realm_shard(ctx) {
        return if realm == shard {
            retries.count() as usize
        } else {
            0
        };
    }
    let directory = ctx.db.game_character_directory();
    retries
        .iter()
        .filter_map(|retry| bsatn::from_slice::<MailParcel>(&retry.parcel).ok())
        .filter(|parcel| {
            directory
                .guid()
                .find(parcel.mail.recipient_guid)
                .is_some_and(|entry| entry.world == shard)
        })
        .count()
}

#[cfg(test)]
mod tests {
    use super::route_wait;

    #[test]
    fn a_parcel_routes_again_after_a_wait_that_grows_with_its_mails_age_to_30_seconds() {
        let seconds = |age: i64| route_wait(age * 1_000_000) / 1_000_000;
        assert_eq!(seconds(0), 1);
        assert_eq!(seconds(8), 1);
        assert_eq!(seconds(60), 7);
        assert_eq!(seconds(160), 20);
        assert_eq!(seconds(240), 30);
        assert_eq!(seconds(86_400), 30);
        // A Mail whose creation time lies ahead of this Shard's clock waits the shortest time.
        assert_eq!(seconds(-60), 1);
    }
}
