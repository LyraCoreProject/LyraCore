use lyracore_protocol::{
    codec,
    messages::vanilla::{
        opcodes::{ClientOpcodeMessage, ServerOpcodeMessage},
        SMSG_SEND_MAIL_RESULT_MailResultTwo as MailResult, CMSG_SEND_MAIL, SMSG_SEND_MAIL_RESULT,
    },
};
use lyracore_shared::{faction::same_team, mail as rules};
use spacetimedb::{ConnectionId, ReducerContext, Table};

use super::{game_native_player, Rollback, Unhandled};
use crate::{
    game_gameobject, game_gameobject_template, game_item_instance, game_item_template,
    mail::{self, MailRefusal},
    mail_text::game_item_text,
    Refusal,
};

// MasterPlayer counts each mark-read request, even for an already read letter.
// Listing the inbox refreshes the count from the saved flags.
#[spacetimedb::table(accessor = game_native_mail_unread, name = "volatile_game_native_mail_unread")]
pub struct NativeMailUnread {
    #[primary_key]
    pub connection_id: ConnectionId,
    pub count: u8,
}
crate::outside_table_catalog!(game_native_mail_unread);

pub(super) fn close(ctx: &ReducerContext, connection: ConnectionId) {
    ctx.db
        .game_native_mail_unread()
        .connection_id()
        .delete(connection);
}

fn remember(ctx: &ReducerContext, connection_id: ConnectionId, count: u8) {
    close(ctx, connection_id);
    ctx.db.game_native_mail_unread().insert(NativeMailUnread {
        connection_id,
        count,
    });
}

pub(super) fn receive(
    ctx: &ReducerContext,
    connection: ConnectionId,
    guid: u64,
    message: ClientOpcodeMessage,
) -> Result<(), Unhandled> {
    let actor = || super::actor(ctx, guid);
    let run = |result: Result<(), Refusal>, reply: &dyn Fn(bool) -> SMSG_SEND_MAIL_RESULT| {
        result.map_err(|cause| Rollback::reply(response(reply(false)), cause))?;
        Ok::<_, Rollback>(response(reply(true)))
    };
    use ClientOpcodeMessage as C;
    let packet = match message {
        C::CMSG_GET_MAIL_LIST(request) => {
            at_mailbox(ctx, &actor()?, request.mailbox.guid())?;
            mail::load_attachments(ctx, guid);
            let mails = mail::inbox(ctx, guid)
                .map(|mail| view(ctx, mail))
                .collect::<Vec<_>>();
            remember(
                ctx,
                connection,
                mails.iter().filter(|mail| !mail.was_read).count() as u8,
            );
            ServerOpcodeMessage::SMSG_MAIL_LIST_RESULT(Box::new(codec::build_mail_list(
                &mails,
                crate::time::now_secs(ctx) as i64,
            )))
        }
        C::MSG_QUERY_NEXT_MAIL_TIME => {
            actor()?;
            ServerOpcodeMessage::MSG_QUERY_NEXT_MAIL_TIME(codec::build_next_mail_time(
                ctx.db
                    .game_native_mail_unread()
                    .connection_id()
                    .find(connection)
                    .map_or_else(|| mail::has_unread(ctx, guid), |row| row.count != 0),
            ))
        }
        C::CMSG_ITEM_TEXT_QUERY(request) => {
            actor()?;
            ServerOpcodeMessage::SMSG_ITEM_TEXT_QUERY_RESPONSE(Box::new(
                codec::build_item_text_response(
                    request.item_text_id,
                    item_text(ctx, guid, request.item_text_id, request.mail_id),
                ),
            ))
        }
        C::CMSG_MAIL_MARK_AS_READ(request) => {
            at_mailbox(ctx, &actor()?, request.mailbox.guid())?;
            let unread = ctx
                .db
                .game_native_mail_unread()
                .connection_id()
                .find(connection)
                .map_or_else(
                    || mail::inbox(ctx, guid).filter(|mail| !mail.was_read).count() as u8,
                    |row| row.count,
                );
            mail::apply_mark_read(ctx, guid, request.mail_id.into())?;
            remember(ctx, connection, unread.saturating_sub(1));
            return Ok(());
        }
        C::CMSG_MAIL_DELETE(request) => {
            at_mailbox(ctx, &actor()?, request.mailbox_id.guid())?;
            let result = mail::apply_delete(ctx, guid, request.mail_id.into());
            run(result, &|ok| {
                codec::build_mail_delete_result(request.mail_id, ok)
            })?
        }
        C::CMSG_MAIL_RETURN_TO_SENDER(request) => {
            at_mailbox(ctx, &actor()?, request.mailbox_id.guid())?;
            run(
                mail::apply_return(ctx, guid, request.mail_id.into()),
                &|ok| codec::build_mail_return_result(request.mail_id, ok),
            )?
        }
        C::CMSG_MAIL_TAKE_MONEY(request) => {
            at_mailbox(ctx, &actor()?, request.mailbox.guid())?;
            run(
                mail::apply_take_money(ctx, guid, request.mail_id.into()),
                &|ok| codec::build_mail_take_money_result(request.mail_id, ok),
            )?
        }
        C::CMSG_MAIL_TAKE_ITEM(request) => {
            at_mailbox(ctx, &actor()?, request.mailbox.guid())?;
            let taken = mail::delivered_mail(ctx, request.mail_id.into())
                .ok_or_else(|| MailRefusal::from(rules::NOT_YOUR_MAIL.to_string()))
                .and_then(|mail| {
                    mail::apply_take_item(ctx, guid, mail.id)?;
                    Ok((mail.item_entry, mail.item_stack_count))
                })
                .map_err(|refusal| {
                    let error = match refusal {
                        MailRefusal::CantCarryMore => codec::MailTakeItemError::CantCarryMore,
                        MailRefusal::InventoryFull => codec::MailTakeItemError::BagsFull,
                        MailRefusal::CodNotAffordable | MailRefusal::NotEnoughMoney => {
                            codec::MailTakeItemError::NotEnoughMoney
                        }
                        MailRefusal::RecipientMailboxFull
                        | MailRefusal::ItemIsSoulbound
                        | MailRefusal::TrialRestricted
                        | MailRefusal::NotYourItem
                        | MailRefusal::Refused(_) => codec::MailTakeItemError::Other,
                    };
                    Rollback::reply(
                        response(codec::build_mail_take_item_result(
                            request.mail_id,
                            Err(error),
                        )),
                        refusal,
                    )
                })?;
            response(codec::build_mail_take_item_result(
                request.mail_id,
                Ok(taken),
            ))
        }
        C::CMSG_SEND_MAIL(request) => {
            at_mailbox(ctx, &actor()?, request.mailbox.guid()).map_err(|cause| {
                Rollback::reply(
                    response(codec::build_mail_send_result(MailResult::ErrInternalError)),
                    cause,
                )
            })?;
            if crate::auth::trial_restricted(ctx, guid) {
                return Err(Rollback::reply(
                    response(codec::build_mail_send_result(
                        MailResult::ErrDisabledForTrialAcc,
                    )),
                    "trial account cannot send mail",
                )
                .into());
            }
            if !rules::within_text_limits(&request.subject, &request.body) {
                return Err(Rollback::silent(rules::OVER_SEND_LIMITS).into());
            }
            if request.cash_on_delivery_amount > rules::MAX_COD_COPPER {
                report_excessive_cod(ctx, guid, request.cash_on_delivery_amount);
                // Commit the staff notifications without sending a mail result.
                return Ok(());
            }
            if request.receiver.is_empty() {
                return Err(Rollback::silent("mail: empty recipient").into());
            }
            let pending = send_letter(ctx, connection, guid, *request).map_err(|refusal| {
                Rollback::reply(
                    response(codec::build_mail_send_result(refusal)),
                    "mail send refused",
                )
            })?;
            if pending {
                return Ok(());
            }
            response(codec::build_mail_send_result(MailResult::Ok))
        }
        C::CMSG_MAIL_CREATE_TEXT_ITEM(request) => {
            at_mailbox(ctx, &actor()?, request.mailbox.guid())?;
            crate::mail_text::apply_copy_letter(ctx, guid, request.mail_id.into()).map_err(
                |refusal| {
                    let error = match refusal {
                        MailRefusal::InventoryFull => codec::MailMadePermanentError::BagsFull,
                        MailRefusal::CantCarryMore
                        | MailRefusal::NotEnoughMoney
                        | MailRefusal::CodNotAffordable
                        | MailRefusal::RecipientMailboxFull
                        | MailRefusal::ItemIsSoulbound
                        | MailRefusal::TrialRestricted
                        | MailRefusal::NotYourItem
                        | MailRefusal::Refused(_) => codec::MailMadePermanentError::Other,
                    };
                    Rollback::reply(
                        response(codec::build_mail_made_permanent_result(
                            request.mail_id,
                            Err(error),
                        )),
                        refusal,
                    )
                },
            )?;
            response(codec::build_mail_made_permanent_result(
                request.mail_id,
                Ok(()),
            ))
        }
        other => return Err(Unhandled::Declined(other)),
    };
    Ok(super::send(ctx, connection, packet, false)?)
}

fn report_excessive_cod(ctx: &ReducerContext, guid: u64, cod: u32) {
    let report = format!(
        "[PassiveAnticheat] Character {guid} attempted to send more than 10000g COD mail ({cod} copper)"
    );
    spacetimedb::log::warn!("{report}");
    super::realm_mail::report_staff(ctx, report);
}

pub(crate) fn notify_staff(ctx: &ReducerContext, report: String) {
    let packet = super::bounded(ServerOpcodeMessage::SMSG_MESSAGECHAT(Box::new(
        codec::build_gm_system_message(report),
    )));
    for player in ctx.db.game_native_player().iter() {
        if crate::auth::gm_level(ctx, player.account_id) > 0 {
            super::send_raw(
                ctx,
                player.connection_id,
                packet.opcode,
                packet.body.clone(),
                false,
            );
        }
    }
}

fn response(packet: SMSG_SEND_MAIL_RESULT) -> ServerOpcodeMessage {
    ServerOpcodeMessage::SMSG_SEND_MAIL_RESULT(Box::new(packet))
}

fn at_mailbox(
    ctx: &ReducerContext,
    actor: &crate::WorldEntity,
    mailbox_guid: u64,
) -> Result<(), Refusal> {
    let at = crate::world::position(ctx, actor);
    let in_range = ctx
        .db
        .game_gameobject()
        .guid()
        .find(super::object::server_id(ctx, mailbox_guid))
        .is_some_and(|mailbox| {
            !mailbox.despawned
                && mailbox.map_id == actor.map_id
                && mailbox.instance_id == actor.instance_id
                && ctx
                    .db
                    .game_gameobject_template()
                    .entry()
                    .find(mailbox.template_entry)
                    .is_some_and(|template| template.type_id == rules::MAILBOX_GO_TYPE)
                && (mailbox.x - at.x).powi(2)
                    + (mailbox.y - at.y).powi(2)
                    + (mailbox.z - at.z).powi(2)
                    <= crate::npc_interaction::INTERACTION_RANGE_SQ
        });
    if in_range {
        Ok(())
    } else {
        Err(rules::not_at_mailbox(mailbox_guid).into())
    }
}

fn send_letter(
    ctx: &ReducerContext,
    connection: ConnectionId,
    sender_guid: u64,
    request: CMSG_SEND_MAIL,
) -> Result<bool, MailResult> {
    let sender =
        crate::helpers::character_by_guid(ctx, sender_guid).ok_or(MailResult::ErrInternalError)?;
    use super::directory::game_character_profile;
    let candidates: Vec<(u64, u8)> = if crate::peer::realm_shard(ctx).is_some() {
        ctx.db
            .game_character_profile()
            .iter()
            .filter(|profile| {
                !profile.deleted && profile.name.eq_ignore_ascii_case(&request.receiver)
            })
            .map(|profile| (profile.guid, profile.race))
            .collect()
    } else {
        crate::helpers::characters_by_name(ctx, &request.receiver)
            .map(|character| (character.guid, character.race))
            .collect()
    };
    if candidates.is_empty() {
        return Err(MailResult::ErrRecipientNotFound);
    }
    if candidates
        .iter()
        .any(|character| character.0 == sender_guid)
    {
        return Err(MailResult::ErrCannotSendToSelf);
    }
    // An online receiver's trial status is known before the postage check.
    if let [(guid, _)] = candidates.as_slice() {
        if super::has_world_session(ctx, *guid)
            && crate::auth::trial_restricted(ctx, *guid)
            && !crate::auth::is_game_master(ctx, sender_guid)
        {
            return Err(MailResult::ErrDisabledForTrialAcc);
        }
    }
    // vmangos answers a poor sender, then a full mailbox, before it compares teams.
    let attached_money = request.money.as_int();
    mail::check_postage(ctx, sender_guid, attached_money).map_err(send_refusal_result)?;
    if candidates
        .iter()
        .all(|character| mail::mailbox_is_full(ctx, character.0))
    {
        return Err(MailResult::ErrRecipientCapReached);
    }
    let mut reachable = candidates
        .iter()
        .filter(|character| same_team(sender.race, character.1));
    let recipient = reachable.next();
    if reachable.next().is_some() {
        return Err(MailResult::ErrRecipientNotFound);
    }
    let letter = mail::OutgoingMail {
        recipient_guid: recipient.unwrap_or(&candidates[0]).0,
        subject: request.subject,
        body: request.body,
        money: attached_money,
        cod: request.cash_on_delivery_amount,
        item_guid: request.item.guid(),
    };
    if let Some(realm) = crate::peer::realm_shard(ctx) {
        use super::realm_mail::Decision;
        // A remote full mailbox takes precedence over team and attachment errors.
        let initial = if recipient.is_none() {
            Decision::OtherTeam
        } else {
            match mail::validate_send(ctx, sender_guid, &letter) {
                Ok(_) => Decision::Send,
                Err(MailRefusal::TrialRestricted) => Decision::Trial,
                Err(_) => Decision::Invalid,
            }
        };
        super::realm_mail::submit(
            ctx,
            realm,
            crate::account_ownership::SessionActor {
                guid: sender_guid,
                ownership: None,
            },
            Some(connection.to_u128()),
            letter,
            initial,
        )
        .map_err(|_| MailResult::ErrInternalError)?;
        return Ok(true);
    }
    if recipient.is_none() {
        return Err(MailResult::ErrNotYourTeam);
    }
    mail::apply_send(ctx, sender_guid, letter).map_err(send_refusal_result)?;
    Ok(false)
}

pub(super) fn finish_send(
    ctx: &ReducerContext,
    answer: super::realm_mail::Reply,
) -> Result<(), String> {
    use super::realm_mail::Decision;
    let submission = answer.submission;
    let sender = submission.actor.guid;
    let connection = submission.connection.map(ConnectionId::from_u128);
    if let Some(id) = connection {
        if super::world_session(ctx, sender).is_none_or(|player| player.connection_id != id) {
            return Ok(());
        }
    } else if crate::account_ownership::require_actor(ctx, submission.actor).is_err() {
        return Ok(());
    }
    let letter = submission.letter;
    let result = match answer.decision {
        Decision::Full => MailResult::ErrRecipientCapReached,
        Decision::Missing => MailResult::ErrRecipientNotFound,
        Decision::OtherTeam => MailResult::ErrNotYourTeam,
        Decision::Invalid => MailResult::ErrInternalError,
        Decision::Trial => MailResult::ErrDisabledForTrialAcc,
        Decision::Suppress => MailResult::Ok,
        Decision::Send => match mail::validate_current_send(ctx, sender, &letter) {
            Err(refusal) => send_refusal_result(refusal),
            Ok((cost, item)) => {
                // Propagate any error after mutation so the peer reducer rolls back.
                mail::commit_send(ctx, sender, letter, cost, item).map_err(String::from)?;
                MailResult::Ok
            }
        },
    };
    if let Some(id) = connection {
        super::send(
            ctx,
            id,
            response(codec::build_mail_send_result(result)),
            false,
        )?;
    }
    Ok(())
}

fn send_refusal_result(refusal: MailRefusal) -> MailResult {
    match refusal {
        MailRefusal::TrialRestricted => MailResult::ErrDisabledForTrialAcc,
        MailRefusal::NotEnoughMoney => MailResult::ErrNotEnoughMoney,
        MailRefusal::RecipientMailboxFull => MailResult::ErrRecipientCapReached,
        // vmangos HandleSendMailCallback answers MAIL_ERR_INTERNAL_ERROR for a missing item and
        // for one that fails CanBeTraded.
        MailRefusal::ItemIsSoulbound
        | MailRefusal::NotYourItem
        | MailRefusal::CantCarryMore
        | MailRefusal::InventoryFull
        | MailRefusal::CodNotAffordable
        | MailRefusal::Refused(_) => MailResult::ErrInternalError,
    }
}

fn item_text(ctx: &ReducerContext, guid: u64, text_id: u32, item_hint: u32) -> String {
    let body = mail::delivered_mail(ctx, text_id.into())
        .filter(|mail| mail.recipient_guid == guid)
        .map(|mail| mail.body);
    let owns_item = text_id != 0
        && item_hint != 0
        && ctx
            .db
            .game_item_instance()
            .by_owner_guid()
            .filter(guid)
            .any(|item| item.guid as u32 == item_hint && item.item_text_id == text_id);
    if body.is_none() && !owns_item {
        return String::new();
    }
    if let Some(body) = body {
        return body;
    }
    ctx.db
        .game_item_text()
        .id()
        .find(text_id)
        .map(|text| text.text)
        .unwrap_or_default()
}

fn view(ctx: &ReducerContext, mail: mail::Mail) -> codec::MailView {
    let template = ctx.db.game_item_template().entry().find(mail.item_entry);
    codec::MailView {
        read_deadline_secs: crate::mail_timer::read_deadline(ctx, mail.id)
            .map(|at| at.to_micros_since_unix_epoch().div_euclid(1_000_000)),
        id: mail.id,
        sender_guid: mail.sender_guid,
        subject: mail.subject,
        body: mail.body,
        item_entry: mail.item_entry,
        item_stack_count: mail.item_stack_count,
        item_durability: mail.item_durability,
        item_spell_charges: template.as_ref().map_or(0, |t| t.spellcharges_1),
        max_durability: template.map_or(0, |t| t.max_durability),
        item_enchant_id: mail.item_enchant_id,
        item_soulbound: mail.item_soulbound,
        money: mail.money,
        cod: mail.cod,
        was_read: mail.was_read,
        created_at_secs: mail
            .created_at
            .to_micros_since_unix_epoch()
            .div_euclid(1_000_000),
        random_property_id: mail.random_property_id,
        sender_kind: mail.sender_kind,
        sender_entry: mail.sender_entry,
        check_flags: mail.check_flags,
        mail_template_id: mail.mail_template_id,
        deliver_secs: mail
            .deliver_micros
            .saturating_add(999_999)
            .div_euclid(1_000_000),
    }
}

pub(crate) fn arrived(ctx: &ReducerContext, recipient_guid: u64) {
    if let Some(player) = super::world_session(ctx, recipient_guid) {
        let counts = ctx.db.game_native_mail_unread();
        if let Some(mut row) = counts.connection_id().find(player.connection_id) {
            row.count = row.count.wrapping_add(1);
            counts.connection_id().update(row);
        }
    }
    super::send_to_character(
        ctx,
        recipient_guid,
        ServerOpcodeMessage::SMSG_RECEIVED_MAIL(codec::build_received_mail()),
        super::EncodeFailure::Panic,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_attachment_vmangos_refuses_answers_the_internal_error() {
        for refusal in [
            MailRefusal::ItemIsSoulbound,
            MailRefusal::NotYourItem,
            MailRefusal::from("bank slot".to_string()),
        ] {
            assert_eq!(
                send_refusal_result(refusal),
                MailResult::ErrInternalError,
                "MailHandler.cpp answers MAIL_ERR_INTERNAL_ERROR"
            );
        }
        assert_eq!(
            send_refusal_result(MailRefusal::NotEnoughMoney),
            MailResult::ErrNotEnoughMoney
        );
    }

    #[test]
    fn a_full_recipient_mailbox_answers_the_recipient_cap_error() {
        assert_eq!(
            send_refusal_result(MailRefusal::RecipientMailboxFull),
            MailResult::ErrRecipientCapReached
        );
    }
}
