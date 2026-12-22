//! GM tickets: the ticket window's requests and the Operator reducers that answer a ticket. See
//! docs/schema.md#gm-tickets-modulesrcnativeticketrs.

pub(super) mod queue;
pub(crate) mod review;
use lyracore_protocol::{
    codec::{self, GmTicketResult, GmTicketView},
    messages::vanilla::{
        opcodes::{ClientOpcodeMessage, ServerOpcodeMessage},
        SMSG_QUERY_TIME_RESPONSE,
    },
};
use review::game_gm_ticket_review;
use spacetimedb::{log, reducer, table, ConnectionId, ReducerContext, SpacetimeType, Table};

use super::{game_native_world_connection, EncodeFailure, Rollback, Unhandled};
use crate::helpers::require_operator;

// vmangos `TicketType` ends here; a create naming a later category is dropped.
const CATEGORIES: [&str; 11] = [
    "Unknown",
    "Stuck",
    "Behavior",
    "Guild",
    "Item",
    "Environment",
    "Creature",
    "Quest",
    "Technical",
    "Billing",
    "Character",
];
// Player::IsAcceptTickets requires SEC_GAMEMASTER, even for staff above SEC_PLAYER.
const SEC_GAMEMASTER: u8 = 3;
const SECONDS_PER_DAY: f32 = 86_400.0;
// vmangos `mangos_string` 2047 and 2048.
const READ_ONLY: &str = "This ticket has already been completed. Please open a new one.";
const ANSWERED: &str = "Your ticket has been edited with a response.";

/// A Character's one open or completed ticket.
#[table(accessor = game_gm_ticket)]
pub struct GmTicket {
    #[primary_key]
    pub character_guid: u64,
    /// The number a completed ticket shows, allocated on this Shard.
    #[auto_inc]
    pub ticket_number: u64,
    pub category: u8,
    pub message: String,
    /// Where the client said the Character stood when it submitted.
    pub map_id: u32,
    pub x: f32,
    pub y: f32,
    pub z: f32,
    /// Orders the queue across Transfers, which allocate a fresh local number.
    pub created_at_micros: u64,
    pub modified_at_micros: u64,
    /// None while open. A completed ticket holds the answer, which can be empty.
    pub answer: Option<String>,
}

/// Closed tickets stay on the closing Shard, independent of the Character's lifetime.
#[table(accessor = game_closed_gm_ticket)]
pub struct ClosedGmTicket {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub ticket: GmTicket,
    pub closed_by: TicketCloser,
    pub closed_at_micros: u64,
    #[default(None::<review::Review>)]
    pub review: Option<review::Review>,
}

#[derive(SpacetimeType)]
pub enum TicketCloser {
    Player(u64),
    Operator(spacetimedb::Identity),
}

/// Character notification opt-in. Never grants GM authority.
#[table(accessor = game_gm_ticket_listener)]
pub struct GmTicketListener {
    #[primary_key]
    pub character_guid: u64,
    pub account_id: u64,
}

/// The one row of this Shard's ticket queue. No row means open to every level.
#[table(accessor = game_gm_ticket_system)]
pub struct GmTicketSystem {
    #[primary_key]
    pub id: u8,
    pub enabled: bool,
    pub min_level: u32,
    /// Time of the latest queue change or Native Host startup.
    pub last_change_micros: u64,
    #[default(7u8)]
    pub admin_security: u8,
    /// Zero delegates to the original database sequence until the first explicit reset.
    #[default(0u64)]
    pub next_number: u64,
}

/// One post-support survey a Character submitted, vmangos `gm_surveys` and `gm_subsurveys`. It
/// stays after the Character is deleted.
#[table(accessor = game_gm_survey)]
pub struct GmSurvey {
    #[primary_key]
    #[auto_inc]
    pub survey_id: u64,
    pub character_guid: u64,
    pub main_survey: u32,
    pub answers: Vec<GmSurveyAnswer>,
    pub comment: String,
    pub created_at_micros: u64,
}

#[derive(SpacetimeType)]
pub struct GmSurveyAnswer {
    pub question_id: u32,
    pub rank: u8,
    pub comment: String,
}

crate::outside_table_catalog!(
    game_gm_ticket,
    game_closed_gm_ticket,
    game_gm_ticket_listener,
    game_gm_ticket_system,
    game_gm_survey,
);

crate::character_owned!(delete, fn sweep_delete_game_gm_ticket(ctx, character_guid) {
    if ctx.db.game_gm_ticket().character_guid().delete(character_guid) { queue::publish(ctx); }
});
crate::character_owned!(delete, fn sweep_delete_game_gm_ticket_listener(ctx, character_guid) {
    ctx.db.game_gm_ticket_listener().character_guid().delete(character_guid);
});
crate::character_owned!(transfer, fn sweep_transfer_game_gm_ticket_listener(ctx, character_guid, io) {
    table = game_gm_ticket_listener,
    primary_key = character_guid,
});
crate::character_owned!(transfer, fn sweep_transfer_game_gm_ticket(ctx, character_guid, io) {
    crate::transfer::move_rows(
        ctx,
        io,
        || {
            ctx.db.game_gm_ticket().character_guid().find(character_guid)
                .into_iter().collect::<Vec<_>>()
        },
        |ctx, mut ticket: GmTicket| {
            ticket.ticket_number = allocate_number(ctx);
            ctx.db.game_gm_ticket().insert(ticket);
            queue::publish(ctx);
        },
    );
});

/// The requests the shared decoder does not read.
pub(super) fn handles(opcode: u32) -> bool {
    matches!(
        opcode,
        codec::CMSG_GMTICKET_CREATE_OPCODE
            | codec::CMSG_GMTICKET_UPDATETEXT_OPCODE
            | codec::CMSG_GMSURVEY_SUBMIT_OPCODE
    )
}

pub(super) fn receive_text(
    ctx: &ReducerContext,
    connection_id: ConnectionId,
    guid: u64,
    opcode: u32,
    body: &[u8],
) -> Result<(), Rollback> {
    if opcode == codec::CMSG_GMTICKET_CREATE_OPCODE {
        let request = codec::parse_gm_ticket_create(body).map_err(|error| error.to_string())?;
        create(ctx, connection_id, guid, request)
    } else if opcode == codec::CMSG_GMSURVEY_SUBMIT_OPCODE {
        let request = codec::parse_gm_survey(body).map_err(|error| error.to_string())?;
        submit_survey(ctx, guid, request)
    } else {
        let request = codec::parse_gm_ticket_text(body).map_err(|error| error.to_string())?;
        update_text(ctx, connection_id, guid, request)
    }
}

/// vmangos `HandleGMSurveySubmitOpcode`: keeps the first answer to each question and sends no reply.
fn submit_survey(
    ctx: &ReducerContext,
    guid: u64,
    request: codec::GmSurvey,
) -> Result<(), Rollback> {
    super::available_character(ctx, guid)?;
    let mut answers: Vec<GmSurveyAnswer> = Vec::new();
    for answer in request.answers {
        if answers
            .iter()
            .all(|kept| kept.question_id != answer.question_id)
        {
            answers.push(GmSurveyAnswer {
                question_id: answer.question_id,
                rank: answer.rank,
                comment: answer.comment,
            });
        }
    }
    ctx.db.game_gm_survey().insert(GmSurvey {
        survey_id: 0,
        character_guid: guid,
        main_survey: request.main_survey,
        answers,
        comment: request.comment,
        created_at_micros: crate::time::now(ctx).to_micros_since_unix_epoch() as u64,
    });
    Ok(())
}

pub(super) fn receive(
    ctx: &ReducerContext,
    connection_id: ConnectionId,
    guid: u64,
    message: ClientOpcodeMessage,
) -> Result<(), Unhandled> {
    match message {
        ClientOpcodeMessage::CMSG_GMTICKET_SYSTEMSTATUS => reply(
            ctx,
            connection_id,
            codec::build_gm_ticket_system_status(system(ctx).enabled),
        ),
        ClientOpcodeMessage::CMSG_GMTICKET_GETTICKET => show(ctx, connection_id, guid)?,
        ClientOpcodeMessage::CMSG_GMTICKET_DELETETICKET => {
            let player = super::available_character(ctx, guid)?;
            if let Some(ticket) = ctx.db.game_gm_ticket().character_guid().find(guid) {
                reply_result(ctx, connection_id, GmTicketResult::Deleted);
                notify(ctx, &player.name, &ticket, TicketEvent::Abandoned);
                archive(ctx, ticket, TicketCloser::Player(guid));
                queue::publish(ctx);
                reply(ctx, connection_id, codec::build_gm_ticket(None));
            }
        }
        other => return Err(Unhandled::Declined(other)),
    }
    Ok(())
}

fn create(
    ctx: &ReducerContext,
    connection_id: ConnectionId,
    guid: u64,
    request: codec::GmTicketCreate,
) -> Result<(), Rollback> {
    let level = super::available_entity(ctx, guid)?.level;
    let system = system(ctx);
    if !system.enabled {
        return Ok(());
    }
    let tickets = ctx.db.game_gm_ticket();
    if let Some(held) = tickets.character_guid().find(guid) {
        if held.answer.is_none() {
            reply_result(ctx, connection_id, GmTicketResult::CreateRefused);
            return Ok(());
        }
        // vmangos closes a completed ticket before it checks the new one.
        archive(ctx, held, TicketCloser::Player(guid));
    }
    if level < system.min_level {
        let text = format!(
            "You can't use the ticket system before level {}",
            system.min_level
        );
        super::send(ctx, connection_id, system_message(text), false)?;
        return Ok(());
    }
    if usize::from(request.category) >= CATEGORIES.len() {
        return Ok(());
    }
    let [x, y, z] = request.position;
    let now = crate::time::now_micros(ctx);
    let ticket = tickets.insert(GmTicket {
        character_guid: guid,
        ticket_number: allocate_number(ctx),
        category: request.category,
        message: request.message,
        map_id: request.map_id,
        x,
        y,
        z,
        created_at_micros: now,
        modified_at_micros: now,
        answer: None,
    });
    record_change(ctx);
    let player = super::available_character(ctx, guid)?;
    notify(ctx, &player.name, &ticket, TicketEvent::Created);
    reply_result(ctx, connection_id, GmTicketResult::Created);
    Ok(())
}

fn update_text(
    ctx: &ReducerContext,
    connection_id: ConnectionId,
    guid: u64,
    request: codec::GmTicketText,
) -> Result<(), Rollback> {
    let player = super::available_character(ctx, guid)?;
    let tickets = ctx.db.game_gm_ticket();
    let result = match tickets.character_guid().find(guid) {
        None => GmTicketResult::UpdateRefused,
        Some(ticket) if ticket.answer.is_some() => {
            super::send(
                ctx,
                connection_id,
                system_message(localized(
                    ctx,
                    super::locale::viewer(ctx, guid),
                    2047,
                    READ_ONLY,
                )),
                false,
            )?;
            reply(ctx, connection_id, ticket_packet(ctx, Some(&ticket)));
            GmTicketResult::UpdateRefused
        }
        Some(ticket) => {
            let updated = tickets.character_guid().update(GmTicket {
                category: request.category,
                message: request.message,
                modified_at_micros: crate::time::now_micros(ctx),
                ..ticket
            });
            queue::publish(ctx);
            notify(ctx, &player.name, &updated, TicketEvent::Edited);
            GmTicketResult::Updated
        }
    };
    reply_result(ctx, connection_id, result);
    Ok(())
}

fn show(ctx: &ReducerContext, connection_id: ConnectionId, guid: u64) -> Result<(), Rollback> {
    // vmangos sends the server time ahead of the ticket.
    let time = ServerOpcodeMessage::SMSG_QUERY_TIME_RESPONSE(SMSG_QUERY_TIME_RESPONSE {
        time: crate::time::now_secs(ctx) as u32,
    });
    super::send(ctx, connection_id, time, false)?;
    let ticket = ctx.db.game_gm_ticket().character_guid().find(guid);
    reply(ctx, connection_id, ticket_packet(ctx, ticket.as_ref()));
    if ticket.is_some_and(|ticket| ticket.answer.is_some()) {
        super::send(
            ctx,
            connection_id,
            system_message(localized(
                ctx,
                super::locale::viewer(ctx, guid),
                2048,
                ANSWERED,
            )),
            false,
        )?;
    }
    Ok(())
}

fn ticket_packet(ctx: &ReducerContext, ticket: Option<&GmTicket>) -> (u16, Vec<u8>) {
    let Some(ticket) = ticket else {
        return codec::build_gm_ticket(None);
    };
    // Both timestamps are whole seconds in the ticket window, even across a short clock tick.
    let now = crate::time::now_secs(ctx);
    let age = |micros: u64| now.saturating_sub(micros / 1_000_000) as f32 / SECONDS_PER_DAY;
    let (oldest_open, last_change) = queue::timestamps(ctx);
    let message = displayed(ticket);
    let review = review::get(ctx, ticket.character_guid);
    codec::build_gm_ticket(Some(GmTicketView {
        escalation: review.status,
        viewed: review.viewed,
        message: &message,
        category: ticket.category,
        modified_age: age(ticket.modified_at_micros),
        oldest_ticket_age: oldest_open.map_or(0.0, age),
        last_change_age: if last_change == 0 {
            0.0
        } else {
            age(last_change)
        },
    }))
}

/// vmangos `TicketMgr::GetOldestOpenTicket`: the open ticket submitted first.
fn oldest_open(tickets: impl Iterator<Item = GmTicket>) -> Option<GmTicket> {
    tickets
        .filter(|ticket| ticket.answer.is_none())
        .min_by_key(|ticket| ticket.created_at_micros)
}

/// vmangos `GmTicket::FillPacket`: a completed ticket shows its answer under the Character's text.
fn displayed(ticket: &GmTicket) -> String {
    let Some(answer) = &ticket.answer else {
        return ticket.message.clone();
    };
    let mut text = format!(
        "{}\n\n{}\nCustomer ticket #{} completed.\n",
        ticket.message,
        "-".repeat(71),
        ticket.ticket_number
    );
    if !answer.is_empty() {
        text.push_str("\n    GM answer:\n");
        text.push_str(answer);
    }
    text
}

fn system(ctx: &ReducerContext) -> GmTicketSystem {
    ctx.db
        .game_gm_ticket_system()
        .id()
        .find(0)
        .unwrap_or(GmTicketSystem {
            id: 0,
            enabled: true,
            min_level: 0,
            last_change_micros: 0,
            admin_security: 7,
            next_number: 0,
        })
}

impl GmTicketSystem {
    fn take_number(&mut self) -> u64 {
        let number = self.next_number;
        if number != 0 {
            self.next_number = number.checked_add(1).expect("ticket numbers exhausted");
        }
        number
    }
}

fn allocate_number(ctx: &ReducerContext) -> u64 {
    let mut settings = system(ctx);
    let number = settings.take_number();
    if number != 0 {
        save_system(ctx, settings);
    }
    number
}

#[test]
fn resetting_a_ticket_queue_restarts_numbers_even_after_a_second_reset() {
    let mut settings = GmTicketSystem {
        id: 0,
        enabled: true,
        min_level: 0,
        last_change_micros: 0,
        admin_security: 7,
        next_number: 0,
    };
    assert_eq!(settings.take_number(), 0);
    for _ in 0..2 {
        settings.next_number = 1;
        assert_eq!(settings.take_number(), 1);
        assert_eq!(settings.take_number(), 2);
    }
}

fn save_system(ctx: &ReducerContext, row: GmTicketSystem) {
    let rows = ctx.db.game_gm_ticket_system();
    if rows.id().find(row.id).is_some() {
        rows.id().update(row);
    } else {
        rows.insert(row);
    }
}

fn record_change(ctx: &ReducerContext) {
    stamp_change(ctx);
    queue::publish(ctx);
}

/// A restart counts as a change of the queue.
pub(crate) fn restart(ctx: &ReducerContext) {
    stamp_change(ctx);
    if !queue::report_waits(ctx) {
        queue::publish(ctx);
    }
}

fn stamp_change(ctx: &ReducerContext) {
    save_system(
        ctx,
        GmTicketSystem {
            last_change_micros: crate::time::now_micros(ctx),
            ..system(ctx)
        },
    );
}

fn reply(ctx: &ReducerContext, connection_id: ConnectionId, (opcode, body): (u16, Vec<u8>)) {
    super::send_raw(ctx, connection_id, opcode, body, false);
}

fn reply_result(ctx: &ReducerContext, connection_id: ConnectionId, result: GmTicketResult) {
    reply(ctx, connection_id, codec::build_gm_ticket_result(result));
}

fn system_message(text: String) -> ServerOpcodeMessage {
    ServerOpcodeMessage::SMSG_MESSAGECHAT(Box::new(codec::build_gm_system_message(text)))
}

/// The Operator enables ticket notifications for a local GM Character.
#[reducer]
pub fn set_gm_ticket_notifications(
    ctx: &ReducerContext,
    character_name: String,
    enabled: bool,
) -> Result<(), String> {
    require_operator(ctx)?;
    let player = crate::helpers::character_by_name(ctx, &character_name)
        .ok_or_else(|| format!("no player named {character_name}"))?;
    let listeners = ctx.db.game_gm_ticket_listener();
    if enabled && crate::auth::gm_level(ctx, player.account_id) < SEC_GAMEMASTER {
        return Err("ticket notifications require a Game Master".into());
    }
    listeners.character_guid().delete(player.guid);
    if enabled {
        listeners.insert(GmTicketListener {
            character_guid: player.guid,
            account_id: player.account_id,
        });
    }
    Ok(())
}

#[derive(SpacetimeType, Clone, Copy)]
enum TicketEvent {
    Created,
    Edited,
    Abandoned,
}

fn localized(ctx: &ReducerContext, locale: u8, id: u32, english: &str) -> String {
    let mut text = english.to_owned();
    super::locale::apply(
        ctx,
        locale,
        lyracore_shared::constants::localized_text::SYSTEM,
        id,
        &mut text,
    );
    text
}

fn ticket_notice(template: &str, name: &str, category: &str, number: u64) -> String {
    template
        .replacen("%s", name, 1)
        .replacen("%s", category, 1)
        .replacen("%d", &number.to_string(), 1)
}

#[test]
fn translated_ticket_notices_keep_name_category_and_number() {
    assert_eq!(
        ticket_notice(
            "Nouveau ticket de %s. Catégorie : %s. Entrée ticket : %d.",
            "Lina",
            "Quest",
            42
        ),
        "Nouveau ticket de Lina. Catégorie : Quest. Entrée ticket : 42."
    );
    assert_eq!(
        ticket_notice("%s edited %d", "Lina", "Quest", 42),
        "Lina edited 42"
    );
}

/// World::SendGMTicketText, mangos_string 2052, 2053 and 2002.
fn notify(ctx: &ReducerContext, name: &str, ticket: &GmTicket, event: TicketEvent) {
    let notice = TicketNotice {
        name: name.to_owned(),
        category: ticket.category,
        number: ticket.ticket_number,
        event,
        sent_secs: crate::time::now_secs(ctx),
    };
    notify_local(ctx, &notice);
    if let Some(realm) = crate::peer::realm_shard(ctx) {
        super::peer_call::send(ctx, realm, &notice);
    }
}

// Only the notice travels. Each World checks current GM permissions, the
// listener preference and locale. Ticket text and staff notes remain private.
#[derive(SpacetimeType)]
pub(super) struct TicketNotice {
    name: String,
    category: u8,
    number: u64,
    event: TicketEvent,
    sent_secs: u64,
}

impl super::peer_call::Call for TicketNotice {
    const KIND: super::peer_call::CallKind = super::peer_call::CallKind::TicketNotice;
    fn subject(&self) -> String {
        format!("GM ticket notice {}", self.number)
    }
}

impl TicketNotice {
    fn current(&self, now: u64) -> bool {
        now.saturating_sub(self.sent_secs) <= 10
    }
    fn destinations<T: Eq>(
        worlds: impl IntoIterator<Item = T>,
        source: T,
    ) -> impl Iterator<Item = T> {
        worlds.into_iter().filter(move |world| *world != source)
    }
    pub(super) fn apply(self, ctx: &ReducerContext) -> Result<(), String> {
        if let Some(realm) = crate::peer::realm_shard(ctx) {
            crate::peer::require_sender(ctx, Some(realm))?;
            if self.current(crate::time::now_secs(ctx)) {
                notify_local(ctx, &self);
            }
        } else {
            super::directory::require_world(ctx)?;
            if self.current(crate::time::now_secs(ctx)) {
                for world in Self::destinations(super::directory::worlds(ctx), ctx.sender()) {
                    super::peer_call::send(ctx, world, &self);
                }
            }
        }
        Ok(())
    }
    pub(super) fn answered(
        self,
        ctx: &ReducerContext,
        outcome: super::peer_call::Outcome,
    ) -> super::peer_call::Answer {
        use super::peer_call::{Answer, Outcome};
        if self.current(crate::time::now_secs(ctx)) && matches!(outcome, Outcome::Undelivered(_)) {
            Answer::Resend
        } else {
            Answer::Settled
        }
    }
}

#[test]
fn ticket_notices_skip_the_sending_world_and_expire_before_a_late_reconnect() {
    let peers: Vec<_> = TicketNotice::destinations([1, 2, 3], 2).collect();
    assert_eq!(peers, [1, 3]);
    for event in [
        TicketEvent::Created,
        TicketEvent::Edited,
        TicketEvent::Abandoned,
    ] {
        let notice = TicketNotice {
            name: "Lina".into(),
            category: 2,
            number: 1,
            event,
            sent_secs: 45,
        };
        assert!(notice.current(55));
        assert!(!notice.current(56));
    }
}

fn notify_local(ctx: &ReducerContext, notice: &TicketNotice) {
    let (id,english)=match notice.event{
        TicketEvent::Created=>(2052,"|cff00ff00New ticket from|r|cffff00ff %s.|r |cff00ff00Category:|r|cffff00ff %s.|r |cff00ff00Ticket entry:|r|cffff00ff %d.|r"),
        TicketEvent::Edited=>(2053,"|cff00ff00Character|r|cffff00ff %s |r|cff00ff00edited their ticket. Ticket entry:|r|cffff00ff %d.|r"),
        TicketEvent::Abandoned=>(2002,"|cff00ff00Character|r|cffff00ff %s |r|cff00ff00abandoned their ticket. Ticket entry:|r|cffff00ff %d.|r"),
    };
    broadcast(ctx, |locale| {
        let template = localized(ctx, locale, id, english);
        let category = CATEGORIES
            .get(usize::from(notice.category))
            .copied()
            .unwrap_or_default();
        ticket_notice(&template, &notice.name, category, notice.number)
    });
}

fn broadcast(ctx: &ReducerContext, text: impl Fn(u8) -> String) {
    for listener in ctx.db.game_gm_ticket_listener().iter() {
        let Some(player) = super::world_session(ctx, listener.character_guid) else {
            continue;
        };
        if player.account_id != listener.account_id
            || super::available_entity(ctx, player.character_guid).is_err()
        {
            continue;
        }
        let Some(connection) = ctx
            .db
            .game_native_world_connection()
            .connection_id()
            .find(player.connection_id)
        else {
            continue;
        };
        if super::current_account(ctx, &connection, player.account_id)
            .is_ok_and(|account| account.gm_level >= SEC_GAMEMASTER)
        {
            let packet = super::bounded(system_message(text(player.locale)));
            super::send_raw(ctx, player.connection_id, packet.opcode, packet.body, false);
        }
    }
}

fn open_ticket(ctx: &ReducerContext, character_name: &str) -> Result<GmTicket, String> {
    let character = crate::helpers::character_by_name(ctx, character_name)
        .ok_or_else(|| format!("no player named {character_name}"))?;
    ctx.db
        .game_gm_ticket()
        .character_guid()
        .find(character.guid)
        .filter(|ticket| ticket.answer.is_none())
        .ok_or_else(|| format!("{character_name} has no open GM ticket"))
}

pub(crate) fn restore(
    ctx: &ReducerContext,
    character_guid: u64,
    ticket: crate::character_migration::MigratedTicket,
    assigned_to: u64,
) -> Result<(), String> {
    if usize::from(ticket.category) >= CATEGORIES.len()
        || ticket.escalation > 3
        || ![ticket.x, ticket.y, ticket.z].iter().all(|v| v.is_finite())
    {
        return Err("invalid source GM ticket".into());
    }
    let micros = |seconds: u64| {
        seconds
            .checked_mul(1_000_000)
            .ok_or("invalid GM ticket timestamp")
    };
    ctx.db.game_gm_ticket().insert(GmTicket {
        character_guid,
        ticket_number: allocate_number(ctx),
        category: ticket.category,
        message: ticket.message,
        map_id: ticket.map_id,
        x: ticket.x,
        y: ticket.y,
        z: ticket.z,
        created_at_micros: micros(ticket.created_secs)?,
        modified_at_micros: micros(ticket.modified_secs)?,
        answer: ticket.completed.then(|| ticket.response.clone()),
    });
    ctx.db.game_gm_ticket_review().insert(review::Review {
        character_guid,
        assigned_to,
        status: if assigned_to == 0 {
            ticket.escalation & !1
        } else {
            ticket.escalation
        },
        viewed: ticket.viewed,
        comment: ticket.comment,
        response: ticket.response,
    });
    record_change(ctx);
    Ok(())
}

fn archive(ctx: &ReducerContext, ticket: GmTicket, closed_by: TicketCloser) {
    let reviews = ctx.db.game_gm_ticket_review();
    let review = reviews.character_guid().find(ticket.character_guid);
    reviews.character_guid().delete(ticket.character_guid);
    ctx.db
        .game_gm_ticket()
        .character_guid()
        .delete(ticket.character_guid);
    ctx.db.game_closed_gm_ticket().insert(ClosedGmTicket {
        id: 0,
        ticket,
        closed_by,
        closed_at_micros: crate::time::now_micros(ctx),
        review,
    });
}

/// vmangos `.ticket close`: closes an open ticket without an answer.
#[reducer]
pub fn close_gm_ticket(ctx: &ReducerContext, character_name: String) -> Result<(), String> {
    require_operator(ctx)?;
    queue::resolve(ctx, character_name, None)
}

fn finish(
    ctx: &ReducerContext,
    ticket: GmTicket,
    operator: spacetimedb::Identity,
    answer: Option<String>,
) {
    if let Some(answer) = answer {
        complete(ctx, ticket, answer);
        return;
    }
    let guid = ticket.character_guid;
    let number = ticket.ticket_number;
    archive(ctx, ticket, TicketCloser::Operator(operator));
    record_change(ctx);
    let (opcode, body) = codec::build_gm_ticket_result(GmTicketResult::Deleted);
    super::send_raw_to_character(ctx, guid, opcode, body);
    log::info!("close_gm_ticket: {guid} ticket {number}");
}

/// vmangos `.ticket complete`: the Character reads the answer now, or when it next asks.
#[reducer]
pub fn complete_gm_ticket(
    ctx: &ReducerContext,
    character_name: String,
    answer: String,
) -> Result<(), String> {
    require_operator(ctx)?;
    if answer.len() > codec::MAX_GMTICKET_BODY || answer.contains('\0') {
        return Err("a GM answer is NUL-free text no longer than a ticket request".into());
    }
    queue::resolve(ctx, character_name, Some(answer))
}

fn complete(ctx: &ReducerContext, mut ticket: GmTicket, answer: String) {
    ticket.answer = Some(answer);
    let ticket = ctx.db.game_gm_ticket().character_guid().update(ticket);
    let guid = ticket.character_guid;
    let (opcode, body) = ticket_packet(ctx, Some(&ticket));
    super::send_raw_to_character(ctx, guid, opcode, body);
    super::send_to_character(
        ctx,
        guid,
        system_message(localized(
            ctx,
            super::locale::viewer(ctx, guid),
            2048,
            ANSWERED,
        )),
        EncodeFailure::Log,
    );
    // The immediate answer shows the previous queue change. Later reads count from this one.
    record_change(ctx);
    log::info!("complete_gm_ticket: {guid} ticket {}", ticket.ticket_number);
}

/// vmangos `GMTickets.Admin.Security` matches the assignee's security level exactly.
#[reducer]
pub fn set_gm_ticket_admin_security(
    ctx: &ReducerContext,
    admin_security: u8,
) -> Result<(), String> {
    require_operator(ctx)?;
    if admin_security > 7 {
        return Err("ticket admin security exceeds SEC_CONSOLE".into());
    }
    save_system(
        ctx,
        GmTicketSystem {
            admin_security,
            ..system(ctx)
        },
    );
    Ok(())
}

/// vmangos `GMTickets.Enable` and `GMTickets.MinLevel`, across this Realm.
#[reducer]
pub fn set_gm_ticket_system(
    ctx: &ReducerContext,
    enabled: bool,
    min_level: u32,
) -> Result<(), String> {
    require_operator(ctx)?;
    queue::configure(ctx, enabled, min_level);
    log::info!("set_gm_ticket_system: enabled {enabled}, min level {min_level}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ticket(answer: Option<&str>) -> GmTicket {
        GmTicket {
            character_guid: 1,
            ticket_number: 12,
            category: 1,
            message: "I am stuck".into(),
            map_id: 0,
            x: 0.0,
            y: 0.0,
            z: 0.0,
            created_at_micros: 0,
            modified_at_micros: 0,
            answer: answer.map(str::to_owned),
        }
    }

    #[test]
    fn the_oldest_open_ticket_is_the_one_submitted_first() {
        let submitted = |ticket_number, created_at_micros, answer| GmTicket {
            ticket_number,
            created_at_micros,
            ..ticket(answer)
        };
        let queue = [
            submitted(1, 30, None),
            submitted(2, 10, Some("done")),
            submitted(3, 20, None),
        ];
        let oldest = oldest_open(queue.into_iter()).map(|ticket| ticket.ticket_number);
        assert_eq!(oldest, Some(3));
    }

    #[test]
    fn an_open_ticket_shows_only_the_characters_text() {
        assert_eq!(displayed(&ticket(None)), "I am stuck");
    }

    #[test]
    fn a_completed_ticket_shows_the_answer_under_the_text() {
        let rule = "-----------------------------------------------------------------------";
        assert_eq!(
            displayed(&ticket(Some("Try /unstuck."))),
            format!(
                "I am stuck\n\n{rule}\nCustomer ticket #12 completed.\n\n    GM answer:\nTry /unstuck."
            )
        );
        assert_eq!(
            displayed(&ticket(Some(""))),
            format!("I am stuck\n\n{rule}\nCustomer ticket #12 completed.\n")
        );
    }
}
