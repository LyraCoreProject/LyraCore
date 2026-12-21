use spacetimedb::{
    reducer, sats::bsatn, table, Identity, ReducerContext, ScheduleAt, SpacetimeType, Table,
    TimeDuration,
};

use super::directory::{self, game_character_directory, game_character_profile};
use super::peer_call::{self, Answer, Outcome};
use crate::{
    items::dynflags::{DynFlags, StoredFlags},
    items::DetachedItem,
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

/// A Mail Parcel and its Item's dynflags, which `game_mail` has no column for.
#[derive(SpacetimeType)]
pub struct FlaggedParcel {
    pub parcel: MailParcel,
    pub dynflags: StoredFlags,
}

#[derive(SpacetimeType)]
pub struct IdentifiedParcel {
    pub parcel: MailParcel,
    pub item_guid: u64,
    pub dynflags: Option<StoredFlags>,
}

#[derive(SpacetimeType)]
pub struct SignedParcel {
    pub item: IdentifiedParcel,
    pub creator_guid: u64,
}

#[derive(SpacetimeType)]
pub struct ItemParcel {
    pub signed: SignedParcel,
    pub original: DetachedItem,
}

/// Peer Call kind 12. `Mail` is a table row, so a column added to `game_mail` needs a new kind.
#[derive(SpacetimeType)]
pub enum Message {
    /// A Mail on its way to its recipient: from a World Shard to the Realm Shard, which routes it
    /// on, or from the Realm Shard to the World Shard that holds the recipient.
    Parcel(MailParcel),
    /// A `Parcel` whose Item has dynflags.
    FlaggedParcel(FlaggedParcel),
    IdentifiedParcel(IdentifiedParcel),
    SignedParcel(SignedParcel),
    Control(Control),
    ItemParcel(ItemParcel),
}

impl Message {
    fn new(
        parcel: MailParcel,
        item_guid: u64,
        dynflags: Option<DynFlags>,
        creator_guid: u64,
        original: Option<DetachedItem>,
    ) -> Self {
        let creator_guid = if parcel.text.is_none() {
            dynflags.map_or(creator_guid, |f| f.crafter_guid)
        } else {
            creator_guid
        };
        let dynflags = dynflags.map(DynFlags::stored);
        if item_guid != 0 || creator_guid != 0 {
            let item = IdentifiedParcel {
                parcel,
                item_guid,
                dynflags,
            };
            return if let Some(original) = original {
                Self::ItemParcel(ItemParcel {
                    signed: SignedParcel { item, creator_guid },
                    original,
                })
            } else if creator_guid == 0 {
                Self::IdentifiedParcel(item)
            } else {
                Self::SignedParcel(SignedParcel { item, creator_guid })
            };
        }
        match dynflags {
            Some(dynflags) => Self::FlaggedParcel(FlaggedParcel { parcel, dynflags }),
            None => Self::Parcel(parcel),
        }
    }

    fn parcel(&self) -> &MailParcel {
        match self {
            Self::Parcel(parcel) => parcel,
            Self::Control(_) => unreachable!("control messages never enter parcel routing"),
            Self::FlaggedParcel(flagged) => &flagged.parcel,
            Self::IdentifiedParcel(item) => &item.parcel,
            Self::SignedParcel(signed) => &signed.item.parcel,
            Self::ItemParcel(row) => &row.signed.item.parcel,
        }
    }

    fn parcel_mut(&mut self) -> &mut MailParcel {
        match self {
            Self::Parcel(parcel) => parcel,
            Self::Control(_) => unreachable!("control messages never enter parcel routing"),
            Self::FlaggedParcel(flagged) => &mut flagged.parcel,
            Self::IdentifiedParcel(item) => &mut item.parcel,
            Self::SignedParcel(signed) => &mut signed.item.parcel,
            Self::ItemParcel(row) => &mut row.signed.item.parcel,
        }
    }

    fn into_parts(self) -> (MailParcel, u64, Option<DynFlags>, u64, Option<DetachedItem>) {
        match self {
            Self::Parcel(parcel) => (parcel, 0, None, 0, None),
            Self::Control(_) => unreachable!("control messages never enter parcel routing"),
            Self::FlaggedParcel(flagged) => (
                flagged.parcel,
                0,
                Some(flagged.dynflags.with_crafter(0)),
                0,
                None,
            ),
            Self::IdentifiedParcel(item) => (
                item.parcel,
                item.item_guid,
                item.dynflags.map(|f| f.with_crafter(0)),
                0,
                None,
            ),
            Self::ItemParcel(row) => {
                let (parcel, guid, flags, creator, _) = Self::SignedParcel(row.signed).into_parts();
                (parcel, guid, flags, creator, Some(row.original))
            }
            Self::SignedParcel(SignedParcel { item, creator_guid }) => {
                let crafter = if item.parcel.text.is_none() {
                    creator_guid
                } else {
                    0
                };
                (
                    item.parcel,
                    item.item_guid,
                    item.dynflags.map(|f| f.with_crafter(crafter)),
                    creator_guid,
                    None,
                )
            }
        }
    }
}

impl peer_call::Call for Message {
    const KIND: peer_call::CallKind = peer_call::CallKind::Mail;

    fn subject(&self) -> String {
        if matches!(self, Self::Control(_)) {
            return "Mail check or staff report".into();
        }
        let parcel = self.parcel();
        format!(
            "Mail {} to Character {}",
            parcel.mail.id, parcel.mail.recipient_guid
        )
    }
}

#[derive(SpacetimeType)]
pub struct Submission {
    pub actor: crate::account_ownership::SessionActor,
    pub connection: Option<u128>,
    pub letter: mail::OutgoingMail,
    policy: mail::MailPolicy,
    initial: Decision,
}

#[derive(SpacetimeType, Clone, Copy, PartialEq, Eq, Debug)]
pub enum Decision {
    Send,
    Full,
    Missing,
    OtherTeam,
    Invalid,
    Trial,
    Suppress,
}

#[derive(SpacetimeType)]
pub struct Check {
    id: u64,
    account: u64,
    recipient: Option<u64>,
}

#[derive(SpacetimeType)]
pub struct Facts {
    id: u64,
    level: u8,
    mailbox: Option<u32>,
}

#[derive(SpacetimeType)]
pub struct Reply {
    pub submission: Submission,
    pub decision: Decision,
}

#[derive(SpacetimeType)]
pub enum Control {
    Staff(String),
    Submit(Submission),
    Check(Check),
    Facts(Facts),
    Reply(Reply),
}

// The Realm owns the query until the recipient's World and, for forced COD tags,
// every World holding an alt have answered. No item or money has moved yet.
#[table(accessor = game_mail_query)]
pub struct MailQuery {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub origin: Identity,
    pub submission: Submission,
    pub account: u64,
    pub holder: Identity,
    pub waiting: Vec<Identity>,
    pub highest: u8,
    pub decision: Decision,
}
crate::outside_table_catalog!(game_mail_query);

fn send_control(ctx: &ReducerContext, target: Identity, control: Control) {
    peer_call::send(ctx, target, &Message::Control(control));
}

fn staff_targets(
    worlds: impl IntoIterator<Item = Identity>,
    origin: Option<Identity>,
) -> impl Iterator<Item = Identity> {
    worlds
        .into_iter()
        .filter(move |world| Some(*world) != origin)
}

fn broadcast(ctx: &ReducerContext, origin: Option<Identity>, report: String) {
    for world in staff_targets(directory::worlds(ctx), origin) {
        if is_peer(ctx, world) {
            send_control(ctx, world, Control::Staff(report.clone()));
        }
    }
}

pub(crate) fn report_staff(ctx: &ReducerContext, report: String) {
    if world_shard(ctx).is_some() {
        broadcast(ctx, None, report);
    } else {
        super::mail::notify_staff(ctx, report.clone());
        if let Some(realm) = realm_shard(ctx) {
            send_control(ctx, realm, Control::Staff(report));
        }
    }
}

pub(crate) fn submit(
    ctx: &ReducerContext,
    realm: Identity,
    actor: crate::account_ownership::SessionActor,
    connection: Option<u128>,
    letter: mail::OutgoingMail,
    initial: Decision,
) -> Result<(), String> {
    let submission = Submission {
        actor,
        connection,
        policy: mail::MailPolicy::read(ctx, letter.cod),
        letter,
        initial,
    };
    peer_call::try_send(ctx, realm, &Message::Control(Control::Submit(submission)))?;
    Ok(())
}

fn reply(ctx: &ReducerContext, origin: Identity, submission: Submission, decision: Decision) {
    send_control(
        ctx,
        origin,
        Control::Reply(Reply {
            submission,
            decision,
        }),
    );
}

fn begin_for_origin(ctx: &ReducerContext, origin: Identity, submission: Submission) {
    let directory = ctx.db.game_character_directory();
    let sender = directory
        .guid()
        .find(submission.actor.guid)
        .filter(|row| row.world == origin);
    let recipient = directory.guid().find(submission.letter.recipient_guid);
    let (Some(sender), Some(recipient)) = (sender, recipient) else {
        reply(ctx, origin, submission, Decision::Missing);
        return;
    };
    let mut worlds = std::collections::BTreeSet::from([recipient.world]);
    if submission.policy.threshold > 0 {
        worlds.extend(
            directory
                .by_account()
                .filter(sender.account_id)
                .map(|row| row.world),
        );
    }
    let query = ctx.db.game_mail_query().insert(MailQuery {
        id: 0,
        origin,
        decision: submission.initial,
        submission,
        account: sender.account_id,
        holder: recipient.world,
        waiting: worlds.into_iter().collect(),
        highest: 0,
    });
    for world in query.waiting {
        send_control(
            ctx,
            world,
            Control::Check(Check {
                id: query.id,
                account: query.account,
                recipient: (world == query.holder).then_some(recipient.guid),
            }),
        );
    }
}

// A World can temporarily refuse Peer Calls during a Transfer. Keep the last
// bounded count from that holder and charge each admission against it while
// parcels wait for routing. Never use a previous holder's count.
#[table(accessor = game_mail_capacity)]
pub struct MailCapacity {
    #[primary_key]
    pub recipient: u64,
    pub holder: Identity,
    pub count: u32,
}
crate::outside_table_catalog!(game_mail_capacity);

fn check(ctx: &ReducerContext, request: Check) {
    let mailbox = request.recipient.and_then(|guid| {
        crate::helpers::character_by_guid(ctx, guid).map(|_| mail::mailbox_count(ctx, guid))
    });
    send_control(
        ctx,
        ctx.sender(),
        Control::Facts(Facts {
            id: request.id,
            level: mail::account_level(ctx, request.account),
            mailbox,
        }),
    );
}

impl MailQuery {
    fn observe(&mut self, world: Identity, facts: Facts) {
        if !self.waiting.contains(&world) {
            return;
        }
        self.waiting.retain(|id| *id != world);
        self.highest = self.highest.max(facts.level);
        if world == self.holder {
            match facts.mailbox {
                None => self.decision = Decision::Missing,
                Some(n) if n as usize > lyracore_shared::mail::RECIPIENT_MAIL_LIMIT => {
                    self.decision = Decision::Full;
                }
                Some(_) => {}
            }
        }
    }
}

fn collect(ctx: &ReducerContext, world: Identity, facts: Facts) {
    let queries = ctx.db.game_mail_query();
    let Some(mut query) = queries.id().find(facts.id) else {
        return;
    };
    let capacities = ctx.db.game_mail_capacity();
    if world == query.holder && query.waiting.contains(&world) {
        let recipient = query.submission.letter.recipient_guid;
        capacities.recipient().delete(recipient);
        if let Some(count) = facts.mailbox {
            capacities.insert(MailCapacity {
                recipient,
                holder: world,
                count,
            });
        }
    }
    query.observe(world, facts);
    if !query.waiting.is_empty() {
        queries.id().update(query);
        return;
    }
    queries.id().delete(query.id);
    let mut submission = query.submission;
    let Some(recipient) = ctx
        .db
        .game_character_directory()
        .guid()
        .find(submission.letter.recipient_guid)
    else {
        reply(ctx, query.origin, submission, Decision::Missing);
        return;
    };
    if recipient.world != query.holder {
        // Transfer moved the mailbox while the query was outstanding.
        begin_for_origin(ctx, query.origin, submission);
        return;
    }
    if query.decision == Decision::Send {
        let letter = &mut submission.letter;
        letter.subject = mail::tag_cod_subject(
            std::mem::take(&mut letter.subject),
            submission.policy.threshold,
            std::iter::once(query.highest),
        );
        if !mail::allow_send(
            ctx,
            submission.actor.guid,
            query.account,
            recipient.account_id,
            letter,
            &submission.policy,
        ) {
            query.decision = Decision::Suppress;
        } else if let Some(mut capacity) = capacities.recipient().find(recipient.guid) {
            capacity.count = capacity.count.saturating_add(1);
            capacities.recipient().update(capacity);
        }
    }
    reply(ctx, query.origin, submission, query.decision);
}

fn control(ctx: &ReducerContext, message: Control) -> Result<(), String> {
    match message {
        Control::Staff(report) if world_shard(ctx).is_some() => {
            directory::require_world(ctx)?;
            broadcast(ctx, Some(ctx.sender()), report);
        }
        Control::Staff(report) => {
            require_sender(ctx, realm_shard(ctx))?;
            super::mail::notify_staff(ctx, report);
        }
        Control::Submit(submission) => {
            directory::require_world(ctx)?;
            begin_for_origin(ctx, ctx.sender(), submission);
        }
        Control::Check(request) => {
            require_sender(ctx, realm_shard(ctx))?;
            check(ctx, request);
        }
        Control::Facts(facts) => {
            directory::require_world(ctx)?;
            collect(ctx, ctx.sender(), facts);
        }
        Control::Reply(answer) => {
            require_sender(ctx, realm_shard(ctx))?;
            super::mail::finish_send(ctx, answer)?;
        }
    }
    Ok(())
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

// Legacy retry rows end after the parcel or its fixed-width DynFlags. An identified
// attachment adds a GUID and optional flags, then a signed letter adds its creator GUID.
fn encode(message: &Message) -> Vec<u8> {
    match message {
        Message::Parcel(parcel) => bsatn::to_vec(parcel),
        Message::Control(_) => unreachable!("control messages never enter parcel routing"),
        Message::FlaggedParcel(flagged) => bsatn::to_vec(flagged),
        Message::IdentifiedParcel(item) => bsatn::to_vec(item),
        Message::SignedParcel(signed) => bsatn::to_vec(signed),
        Message::ItemParcel(row) => bsatn::to_vec(row),
    }
    .expect("Mail parcel encodes")
}

fn decode(bytes: &[u8]) -> Result<Message, String> {
    let mut rest = bytes;
    let parcel: MailParcel = bsatn::from_reader(&mut rest).map_err(|error| error.to_string())?;
    if rest.is_empty() {
        return Ok(Message::Parcel(parcel));
    }
    if let Ok(flags) = peer_call::decode::<StoredFlags>(rest) {
        return Ok(Message::FlaggedParcel(FlaggedParcel {
            parcel,
            dynflags: flags,
        }));
    }
    let item = IdentifiedParcel {
        parcel,
        item_guid: bsatn::from_reader(&mut rest).map_err(|error| error.to_string())?,
        dynflags: bsatn::from_reader(&mut rest).map_err(|error| error.to_string())?,
    };
    if rest.is_empty() {
        return Ok(Message::IdentifiedParcel(item));
    }
    let creator_guid = bsatn::from_reader(&mut rest).map_err(|error| error.to_string())?;
    let signed = SignedParcel { item, creator_guid };
    if rest.is_empty() {
        return Ok(Message::SignedParcel(signed));
    }
    Ok(Message::ItemParcel(ItemParcel {
        signed,
        original: peer_call::decode(rest)?,
    }))
}

// A parcel goes only to a Peer Shard. A call to a Shard that is not one could wait in the outbox,
// out of every Operator's reach, until that Shard comes back.
fn forward(
    ctx: &ReducerContext,
    database: Identity,
    message: Message,
) -> Result<(), OversizedMessage> {
    if !is_peer(ctx, database) {
        later(ctx, &message);
        return Ok(());
    }
    peer_call::try_send(ctx, database, &message)
}

/// How long a parcel waits before it routes again: an eighth of its Mail's age, at least 1 s and
/// at most 30 s. Every attempt takes a slot on the Peer Call lane, so a recipient that refuses for
/// minutes costs a parcel one attempt every 30 s. The Mail carries the age, so no column counts
/// attempts.
fn route_wait(age_micros: i64) -> i64 {
    (age_micros / 8).clamp(FIRST_WAIT_MICROS, LAST_WAIT_MICROS)
}

fn later(ctx: &ReducerContext, message: &Message) {
    let age = ctx.timestamp.to_micros_since_unix_epoch()
        - message
            .parcel()
            .mail
            .created_at
            .to_micros_since_unix_epoch();
    keep(ctx, encode(message), route_wait(age));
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
    let (text, creator_guid) = (row.item_text_id != 0)
        .then(|| ctx.db.game_item_text().id().find(row.item_text_id))
        .flatten()
        .map_or((None, 0), |text| (Some(text.text), text.creator_guid));
    let parcel = MailParcel {
        mail: row.clone(),
        text,
    };
    let item_guid = mail::attached_guid(ctx, row.id);
    let message = Message::new(
        parcel,
        item_guid,
        mail::attached_dynflags(ctx, row.id),
        creator_guid,
        DetachedItem::get(ctx, item_guid),
    );
    let sent = match realm_shard(ctx) {
        Some(realm) => forward(ctx, realm, message),
        None => dispatch(ctx, message),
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

fn dispatch(ctx: &ReducerContext, mut message: Message) -> Result<(), OversizedMessage> {
    let recipient = message.parcel().mail.recipient_guid;
    if let Some(entry) = ctx.db.game_character_directory().guid().find(recipient) {
        forward(ctx, entry.world, message)?;
    } else if ctx
        .db
        .game_character_profile()
        .guid()
        .find(recipient)
        .is_some_and(|profile| profile.deleted)
    {
        let letter = &mut message.parcel_mut().mail;
        let same_account = crate::helpers::same_account(ctx, recipient, letter.sender_guid);
        if let Some(delay) = mail::deletion_return_delay(letter, same_account) {
            *letter = mail::returned_after(ctx, letter.clone(), delay);
            dispatch(ctx, message)?;
        }
    } else {
        later(ctx, &message);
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

fn receive(ctx: &ReducerContext, message: Message) -> Result<(), String> {
    if world_shard(ctx).is_some() {
        dispatch(ctx, message)?;
        return Ok(());
    }
    let (mut parcel, item_guid, dynflags, creator_guid, original) = message.into_parts();
    let guid = parcel.mail.recipient_guid;
    if crate::helpers::character_by_guid(ctx, guid).is_none()
        || crate::transfer::is_in_transit(ctx, guid)
    {
        return Err("Mail recipient is not settled on this World Shard".into());
    }
    parcel.mail.item_text_id = match parcel.text {
        Some(text) => mail_text::import_signed_text(ctx, text, 1, creator_guid)?,
        None if parcel.mail.item_text_id == 0 => 0,
        None => return Err("Mail attachment is missing its Item Text".into()),
    };
    let received = mail::receive_letter(ctx, parcel.mail, dynflags);
    mail::attach_item(ctx, &received, item_guid, original)
}

pub(super) fn apply(ctx: &ReducerContext, message: Message) -> Result<(), String> {
    if let Message::Control(request) = message {
        return control(ctx, request);
    }
    require_forwarder(ctx)?;
    receive(ctx, message)
}

// A failed check holds no valuables. Once a parcel exists, keep it on the
// dedicated routing retry path so it follows the recipient through Transfers.
pub(super) fn answered(
    ctx: &ReducerContext,
    target: Identity,
    message: Message,
    outcome: Outcome,
) -> Answer {
    if let Message::Control(request) = message {
        match (request, outcome) {
            (_, Outcome::Accepted) => {}
            (Control::Check(check), Outcome::Refused(_)) => {
                let Some(query) = ctx.db.game_mail_query().id().find(check.id) else {
                    return Answer::Settled;
                };
                let recipient = query.submission.letter.recipient_guid;
                if ctx
                    .db
                    .game_character_directory()
                    .guid()
                    .find(recipient)
                    .is_none_or(|entry| entry.world != query.holder)
                {
                    ctx.db.game_mail_query().id().delete(check.id);
                    begin_for_origin(ctx, query.origin, query.submission);
                    return Answer::Settled;
                }
                if query.submission.policy.threshold != 0 {
                    return Answer::Resend;
                }
                let Some(capacity) = ctx
                    .db
                    .game_mail_capacity()
                    .recipient()
                    .find(recipient)
                    .filter(|capacity| capacity.holder == target)
                else {
                    return Answer::Resend;
                };
                collect(
                    ctx,
                    target,
                    Facts {
                        id: check.id,
                        level: 0,
                        mailbox: Some(capacity.count),
                    },
                );
            }
            (_, Outcome::Undelivered(_) | Outcome::Refused(_)) => return Answer::Resend,
            (Control::Check(check), Outcome::Abandoned(_)) => {
                let queries = ctx.db.game_mail_query();
                if let Some(query) = queries.id().find(check.id) {
                    queries.id().delete(check.id);
                    reply(ctx, query.origin, query.submission, Decision::Invalid);
                }
            }
            (Control::Submit(submission), Outcome::Abandoned(_)) => {
                let _ = super::mail::finish_send(
                    ctx,
                    Reply {
                        submission,
                        decision: Decision::Invalid,
                    },
                );
            }
            (_, Outcome::Abandoned(_)) => {}
        }
        return Answer::Settled;
    }
    let reason = match outcome {
        Outcome::Accepted => return Answer::Settled,
        Outcome::Refused(reason) | Outcome::Undelivered(reason) => reason,
        Outcome::Abandoned(abandonment) => abandonment.reason("not a Peer Shard"),
    };
    let id = message.parcel().mail.id;
    spacetimedb::log::warn!("Mail {id} through {target} waits: {reason}");
    later(ctx, &message);
    Answer::Settled
}

#[reducer]
pub fn idc_mail_receive(ctx: &ReducerContext, parcel: Vec<u8>) -> Result<(), String> {
    require_forwarder(ctx)?;
    let parcel = bsatn::from_slice(&parcel).map_err(|error| error.to_string())?;
    receive(ctx, Message::Parcel(parcel))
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
            Ok(parcel) => later(ctx, &Message::Parcel(parcel)),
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
    let message = match decode(&retry.parcel) {
        Ok(message) => message,
        Err(error) => {
            spacetimedb::log::error!("Mail parcel {} cannot be read and waits: {error}", retry.id);
            keep(ctx, retry.parcel, KEPT_MICROS);
            return Ok(());
        }
    };
    if realm_shard(ctx).is_none() && world_shard(ctx).is_none() {
        later(ctx, &message);
        return Ok(());
    }
    let sent = match realm_shard(ctx) {
        Some(realm) => forward(ctx, realm, message),
        None => dispatch(ctx, message),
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
        .filter_map(|retry| decode(&retry.parcel).ok())
        .filter(|message| {
            directory
                .guid()
                .find(message.parcel().mail.recipient_guid)
                .is_some_and(|entry| entry.world == shard)
        })
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn query() -> MailQuery {
        let [origin, holder] = [1, 2].map(|n| Identity::from_byte_array([n; 32]));
        MailQuery {
            id: 1,
            origin,
            submission: Submission {
                actor: crate::account_ownership::SessionActor {
                    guid: 7,
                    ownership: None,
                },
                connection: Some(1),
                letter: mail::OutgoingMail {
                    recipient_guid: 9,
                    subject: "Sale".into(),
                    body: String::new(),
                    money: 0,
                    cod: 200,
                    item_guid: 41,
                },
                policy: mail::MailPolicy {
                    threshold: 30,
                    expiry: 60,
                    limit: 2,
                },
                initial: Decision::Send,
            },
            account: 5,
            holder,
            waiting: vec![origin, holder],
            highest: 0,
            decision: Decision::Send,
        }
    }

    #[test]
    fn the_remote_mailbox_limit_precedes_team_and_attachment_errors() {
        for initial in [Decision::Send, Decision::OtherTeam, Decision::Invalid] {
            let mut query = query();
            query.decision = initial;
            query.observe(
                query.holder,
                Facts {
                    id: 1,
                    level: 1,
                    mailbox: Some(101),
                },
            );
            query.observe(
                query.origin,
                Facts {
                    id: 1,
                    level: 2,
                    mailbox: None,
                },
            );
            assert!(query.waiting.is_empty());
            assert_eq!(query.decision, Decision::Full);
        }
    }

    #[test]
    fn an_offline_alt_on_another_world_suppresses_the_cod_tag_at_the_threshold() {
        let mut query = query();
        query.observe(
            query.holder,
            Facts {
                id: 1,
                level: 30,
                mailbox: Some(100),
            },
        );
        query.observe(
            query.origin,
            Facts {
                id: 1,
                level: 1,
                mailbox: None,
            },
        );
        assert_eq!(query.decision, Decision::Send);
        assert_eq!(
            mail::tag_cod_subject(
                "Sale".into(),
                query.submission.policy.threshold,
                std::iter::once(query.highest)
            ),
            "Sale"
        );
    }

    #[test]
    fn excessive_cod_reaches_other_worlds_without_echoing_to_local_staff() {
        let [origin, other, third] = [1, 2, 3].map(|n| Identity::from_byte_array([n; 32]));
        let worlds = [origin, other, third];
        assert_eq!(
            staff_targets(worlds, Some(origin)).collect::<Vec<_>>(),
            [other, third]
        );
        assert_eq!(staff_targets(worlds, None).collect::<Vec<_>>(), worlds);
    }

    fn parcel() -> MailParcel {
        MailParcel {
            mail: Mail {
                id: 3,
                recipient_guid: 7,
                sender_guid: 9,
                subject: "Gift".into(),
                body: String::new(),
                item_entry: 5043,
                item_stack_count: 1,
                item_durability: 0,
                item_enchant_id: 0,
                item_soulbound: false,
                money: 0,
                cod: 0,
                was_read: false,
                created_at: spacetimedb::Timestamp::UNIX_EPOCH,
                random_property_id: 0,
                sender_kind: 0,
                sender_entry: 0,
                check_flags: 0,
                mail_template_id: 0,
                deliver_micros: 0,
                item_text_id: 0,
            },
            text: None,
        }
    }

    #[test]
    fn auction_item_keeps_its_temporary_enchantment_through_mail_forwarding_and_retry() {
        let original = DetachedItem {
            item_guid: 42,
            item: crate::items::StoredItem {
                guid: 42,
                entry: 5043,
                owner_identity: crate::tables::RETIRED_OWNER_IDENTITY,
                owner_guid: 7,
                slot: 23,
                stack_count: 1,
                durability: 7,
                created_at: spacetimedb::Timestamp::from_micros_since_unix_epoch(123),
                enchant_id: 9,
                soulbound: false,
                random_property_id: 117,
                item_text_id: 0,
            },
            temporary_enchantment: Some(crate::items::temporary_enchantment::PausedEnchantment {
                enchant_id: 323,
                remaining_micros: 6_000_000,
                charges: 12,
            }),
        };
        let mut letter = parcel();
        letter.mail.item_durability = 7;
        letter.mail.item_enchant_id = 9;
        letter.mail.random_property_id = 117;
        let message = Message::new(letter, 42, None, 0, Some(original));
        let routed = peer_call::decode::<Message>(&bsatn::to_vec(&message).unwrap()).unwrap();
        let (letter, guid, _, _, original) = decode(&encode(&routed)).unwrap().into_parts();
        let original = original.unwrap();
        assert_eq!(guid, 42);
        assert_eq!(original.item.guid, guid);
        assert_eq!(original.item.created_at.to_micros_since_unix_epoch(), 123);
        assert_eq!(
            crate::items::ItemSnapshot::from(&crate::ItemInstance::from(original.item)),
            letter.mail.snapshot()
        );
        let paused = original.temporary_enchantment.unwrap();
        assert_eq!(
            (paused.enchant_id, paused.remaining_micros, paused.charges),
            (323, 6_000_000, 12)
        );
    }

    #[test]
    fn a_waiting_parcel_keeps_its_items_dynflags() {
        let dynflags = DynFlags {
            crafter_guid: 0,
            unlocked: false,
            wrapped_entry: 25,
            wrapped_unlocked: true,
            gift_creator_guid: 9,
        };
        let crafted = DynFlags {
            crafter_guid: 84,
            ..dynflags
        };
        let mut product = parcel();
        product.text = None;
        product.mail.item_text_id = 0;
        let sent = Message::new(product, 22, Some(crafted), 0, None);
        let restored = decode(&encode(&sent)).unwrap().into_parts();
        assert_eq!((restored.1, restored.2), (22, Some(crafted)));

        let waited = decode(&encode(&Message::new(parcel(), 0, Some(dynflags), 0, None))).unwrap();
        assert_eq!(waited.into_parts().2, Some(dynflags));

        for flags in [None, Some(dynflags)] {
            for (guid, creator) in [(42, 0), (0, 17), (42, 17)] {
                let mut letter = parcel();
                letter.text = Some("Original".into());
                letter.mail.item_text_id = 8;
                let message = Message::new(letter, guid, flags, creator, None);
                let wire = bsatn::to_vec(&message).unwrap();
                assert_eq!(wire[0], if creator == 0 { 2 } else { 3 });
                let routed: Message = peer_call::decode(&wire).unwrap();
                let waited = decode(&encode(&routed)).unwrap();
                let (letter, id, restored, author, _) = waited.into_parts();
                assert_eq!((id, restored, author), (guid, flags, creator));
                assert_eq!(letter.text.as_deref(), Some("Original"));
            }
        }

        // A parcel without dynflags has the bytes a retry row held before they existed.
        let plain = bsatn::to_vec(&parcel()).unwrap();
        assert_eq!(encode(&Message::new(parcel(), 0, None, 0, None)), plain);
        assert_eq!(decode(&plain).unwrap().into_parts().2, None);
    }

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
