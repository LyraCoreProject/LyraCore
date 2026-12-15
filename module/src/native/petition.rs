use lyracore_protocol::{
    codec,
    messages::{
        vanilla::{
            opcodes::{ClientOpcodeMessage, ServerOpcodeMessage},
            BuyResult, GuildCommand, GuildCommandResult, GuildEmblemResult,
            MSG_SAVE_GUILD_EMBLEM_Client, MSG_SAVE_GUILD_EMBLEM_Server, PetitionResult,
            MSG_PETITION_DECLINE, MSG_PETITION_RENAME, MSG_TABARDVENDOR_ACTIVATE, SMSG_BUY_FAILED,
            SMSG_TURN_IN_PETITION_RESULTS,
        },
        Guid,
    },
};
use lyracore_shared::{
    faction::team_for_race,
    guild::{event_kind, fee_kind, GuildRefusal, GUILD_CHARTER_ENTRY},
};
use spacetimedb::{ConnectionId, ReducerContext};

use super::{NativeWorldConnection, Rollback, Unhandled};
use crate::game_item_instance;
use crate::{
    game_world_entity,
    guild::{
        self,
        fee::{self, GuildCharterPurchase, GuildEmblem, GuildEmblemPurchase, GuildFeeRequest},
        petition::{
            self as core, game_guild_petition, game_guild_petition_signature, GuildPetition,
            GuildPetitionOffer, GuildPetitionRename, GuildPetitionSign,
        },
        GuildEvent, GuildOp,
    },
};

// Vendor interaction ends Feign Death even if a later check refuses the purchase.
// Failures after taking money still need a reducer rollback.
pub(super) fn fee_result<T>(
    ctx: &ReducerContext,
    id: ConnectionId,
    result: Result<T, fee::FeeError>,
    reply: &dyn Fn(GuildRefusal) -> Option<ServerOpcodeMessage>,
) -> Result<Option<T>, Rollback> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(fee::FeeError::Refused(reason)) => {
            if let Some(packet) = reply(reason) {
                super::send(ctx, id, packet, false)?;
            }
            Ok(None)
        }
        Err(error) => Err(refused(error.into_text(), reply)),
    }
}

fn save_emblem(
    ctx: &ReducerContext,
    id: ConnectionId,
    guid: u64,
    request: &MSG_SAVE_GUILD_EMBLEM_Client,
) -> Result<(), Rollback> {
    let result = fee::purchase(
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
    if fee_result(ctx, id, result, &|refusal| Some(emblem_refusal(refusal)))?.is_none() {
        return Ok(());
    }
    for message in emblem_saved(ctx, guid)? {
        super::send(ctx, id, message, false)?;
    }
    Ok(())
}

// HandleSaveGuildEmblemOpcode sends both replies to the leader, in this order.
pub(super) fn emblem_saved(
    ctx: &ReducerContext,
    guid: u64,
) -> Result<[ServerOpcodeMessage; 2], Rollback> {
    let guild = guild::member(ctx, guid)
        .and_then(|member| super::guild::view(ctx, member.guild_id))
        .ok_or("guild missing after emblem purchase")?;
    Ok([
        emblem_result(GuildEmblemResult::Success),
        ServerOpcodeMessage::SMSG_GUILD_QUERY_RESPONSE(Box::new(
            codec::build_guild_query_response(&guild),
        )),
    ])
}

pub(super) fn emblem_refusal(refusal: GuildRefusal) -> ServerOpcodeMessage {
    emblem_result(match refusal {
        GuildRefusal::NotInGuild => GuildEmblemResult::NoGuild,
        GuildRefusal::NotLeader => GuildEmblemResult::NotGuildMaster,
        GuildRefusal::NotEnoughMoney => GuildEmblemResult::NotEnoughMoney,
        _ => GuildEmblemResult::NoMessage,
    })
}

pub(super) fn show_list(
    ctx: &ReducerContext,
    id: ConnectionId,
    guid: u64,
    npc: u64,
) -> Result<(), String> {
    crate::spell::remove_feign_death(ctx, guid);
    super::send(
        ctx,
        id,
        ServerOpcodeMessage::SMSG_PETITION_SHOWLIST(Box::new(codec::build_petition_showlist(npc))),
        false,
    )
}

pub(super) fn receive(
    ctx: &ReducerContext,
    connection: &NativeWorldConnection,
    guid: u64,
    message: ClientOpcodeMessage,
) -> Result<(), Unhandled> {
    let id = connection.connection_id;
    use ClientOpcodeMessage as C;
    let forward = |message| -> Result<(), Unhandled> {
        Ok(super::realm_petition::receive(
            ctx, connection, guid, message,
        )?)
    };
    let run = |actor: &crate::Character,
               op,
               reply: &dyn Fn(GuildRefusal) -> Option<ServerOpcodeMessage>| {
        guild::apply_op(ctx, guid, actor.account_id, op)
            .map_err(|refusal| refused(refusal.as_tag().into(), reply))
    };
    match message {
        C::MSG_TABARDVENDOR_ACTIVATE(request) => {
            super::available_character(ctx, guid)?;
            let npc = request.guid.guid();
            if fee::npc_serves(ctx, guid, npc, fee_kind::EMBLEM) {
                crate::spell::interrupt_on_npc_interaction(ctx, guid);
                super::send(
                    ctx,
                    id,
                    ServerOpcodeMessage::MSG_TABARDVENDOR_ACTIVATE(MSG_TABARDVENDOR_ACTIVATE {
                        guid: Guid::new(npc),
                    }),
                    false,
                )?;
            }
        }
        C::CMSG_PETITION_SHOWLIST(request) => {
            super::available_character(ctx, guid)?;
            let npc = request.guid.guid();
            if crate::npc_interaction::gate(
                ctx,
                guid,
                npc,
                crate::npc_interaction::NpcService::PetitionList,
            )
            .is_ok()
            {
                show_list(ctx, id, guid, npc)?;
            }
        }
        C::MSG_SAVE_GUILD_EMBLEM(request) => {
            let Some(_) = local(ctx, guid)? else {
                return forward(C::MSG_SAVE_GUILD_EMBLEM(request));
            };
            save_emblem(ctx, id, guid, &request)?;
        }
        C::CMSG_PETITION_BUY(request) => {
            let Some(_) = local(ctx, guid)? else {
                return forward(C::CMSG_PETITION_BUY(request));
            };
            let npc = request.npc.guid();
            let name = request.name;
            let result = fee::purchase(
                ctx,
                guid,
                GuildFeeRequest::Charter(GuildCharterPurchase {
                    npc_guid: npc,
                    name: name.clone(),
                }),
            );
            let _ = fee_result(ctx, id, result, &|refusal| {
                purchase_refusal(refusal, npc, &name)
            })?;
        }
        C::CMSG_PETITION_QUERY(request) => {
            let Some(_) = local(ctx, guid)? else {
                return forward(C::CMSG_PETITION_QUERY(request));
            };
            if let Some(packet) = query_response(ctx, &request) {
                super::send(ctx, id, packet, false)?;
            }
        }
        C::CMSG_PETITION_SHOW_SIGNATURES(request) => {
            let Some(_) = local(ctx, guid)? else {
                return forward(C::CMSG_PETITION_SHOW_SIGNATURES(request));
            };
            if guild::member(ctx, guid).is_none()
                && core::holds_charter(ctx, guid, request.item.guid())
            {
                if let Some(petition) = view(ctx, request.item.guid()) {
                    super::send(ctx, id, signatures(&petition), false)?;
                }
            }
        }
        C::MSG_PETITION_RENAME(request) => {
            let Some(actor) = local(ctx, guid)? else {
                return forward(C::MSG_PETITION_RENAME(request));
            };
            let charter = request.petition.guid();
            if !core::holds_charter(ctx, guid, charter) {
                return Ok(());
            }
            let name = request.new_name;
            run(
                &actor,
                GuildOp::RenamePetition(GuildPetitionRename {
                    charter_item_guid: charter,
                    name: name.clone(),
                }),
                &|refusal| name_refusal(refusal, &name),
            )?;
            super::send(
                ctx,
                id,
                ServerOpcodeMessage::MSG_PETITION_RENAME(Box::new(MSG_PETITION_RENAME {
                    petition: Guid::new(charter),
                    new_name: name,
                })),
                false,
            )?;
        }
        C::CMSG_OFFER_PETITION(request) => {
            let Some(actor) = local(ctx, guid)? else {
                return forward(C::CMSG_OFFER_PETITION(request));
            };
            let charter = request.petition.guid();
            let Some(target) = crate::helpers::character_by_guid(ctx, request.target.guid())
                .filter(|character| {
                    ctx.db
                        .game_world_entity()
                        .guid()
                        .find(character.guid)
                        .is_some()
                })
            else {
                return Ok(());
            };
            let offer = GuildPetitionOffer {
                charter_item_guid: charter,
                target_guid: target.guid,
                target_team: team_for_race(target.race),
            };
            let reply = |refusal| standing_refusal(refusal, &actor.name);
            if !core::holds_charter(ctx, guid, charter) {
                // Target errors precede the silent refusal for a missing item.
                core::offer_target(ctx, team_for_race(actor.race), &offer)
                    .map_err(|cause| refused(cause.as_tag().into(), &reply))?;
                return Ok(());
            }
            run(&actor, GuildOp::OfferPetition(offer), &reply)?;
        }
        C::CMSG_PETITION_SIGN(request) => {
            let Some(actor) = local(ctx, guid)? else {
                return forward(C::CMSG_PETITION_SIGN(request));
            };
            let charter = request.petition.guid();
            run(
                &actor,
                GuildOp::SignPetition(GuildPetitionSign {
                    charter_item_guid: charter,
                    actor_name: actor.name.clone(),
                    actor_team: team_for_race(actor.race),
                }),
                &|refusal| match refusal {
                    GuildRefusal::CantSignOwn => {
                        Some(sign_result(charter, guid, PetitionResult::CantSignOwn))
                    }
                    _ => standing_refusal(refusal, &actor.name),
                },
            )?;
        }
        C::MSG_PETITION_DECLINE(request) => {
            let Some(actor) = local(ctx, guid)? else {
                return forward(C::MSG_PETITION_DECLINE(request));
            };
            run(
                &actor,
                GuildOp::DeclinePetition {
                    charter_item_guid: request.petition.guid(),
                },
                &|_| None,
            )?;
        }
        C::CMSG_TURN_IN_PETITION(request) => {
            let Some(actor) = local(ctx, guid)? else {
                return forward(C::CMSG_TURN_IN_PETITION(request));
            };
            turn_in(ctx, id, guid, actor.account_id, request.petition.guid())?;
        }
        other => return Err(Unhandled::Declined(other)),
    }
    Ok(())
}

/// Runs the Character Gate; `None` when the Realm, not this World, answers the request.
fn local(ctx: &ReducerContext, guid: u64) -> Result<Option<crate::Character>, Rollback> {
    let actor = super::available_character(ctx, guid)?;
    Ok(crate::peer::realm_shard(ctx).is_none().then_some(actor))
}

fn turn_in(
    ctx: &ReducerContext,
    connection: ConnectionId,
    guid: u64,
    account_id: u64,
    charter: u64,
) -> Result<(), Rollback> {
    if !core::holds_charter(ctx, guid, charter) {
        return Ok(());
    }
    let name = view(ctx, charter).map_or(String::new(), |petition| petition.name);
    guild::apply_op(
        ctx,
        guid,
        account_id,
        GuildOp::TurnInPetition {
            charter_item_guid: charter,
        },
    )
    .map_err(|refusal| {
        refused(refusal.as_tag().into(), &|refusal| match refusal {
            GuildRefusal::AlreadyInGuild => Some(turn_in_result(PetitionResult::AlreadyInGuild)),
            GuildRefusal::NeedMoreSignatures => Some(turn_in_result(PetitionResult::NeedMore)),
            GuildRefusal::NameExists => name_refusal(refusal, &name),
            _ => None,
        })
    })?;
    crate::ItemInstance::delete(ctx, charter);
    super::send(ctx, connection, turn_in_result(PetitionResult::Ok), false)?;
    Ok(())
}

pub(super) fn refused(
    cause: String,
    reply: &dyn Fn(GuildRefusal) -> Option<ServerOpcodeMessage>,
) -> Rollback {
    let Some(refusal) = GuildRefusal::parse_tag(&cause) else {
        return Rollback::from(cause);
    };
    match reply(refusal) {
        Some(packet) => Rollback::reply(packet, cause),
        None => Rollback::silent(cause),
    }
}

fn command(command: GuildCommand, name: &str, result: GuildCommandResult) -> ServerOpcodeMessage {
    ServerOpcodeMessage::SMSG_GUILD_COMMAND_RESULT(Box::new(codec::build_guild_command_result(
        command,
        name.into(),
        result,
    )))
}

fn emblem_result(result: GuildEmblemResult) -> ServerOpcodeMessage {
    ServerOpcodeMessage::MSG_SAVE_GUILD_EMBLEM(MSG_SAVE_GUILD_EMBLEM_Server { result })
}

pub(super) fn turn_in_result(result: PetitionResult) -> ServerOpcodeMessage {
    ServerOpcodeMessage::SMSG_TURN_IN_PETITION_RESULTS(SMSG_TURN_IN_PETITION_RESULTS { result })
}

pub(super) fn sign_result(
    charter: u64,
    signer: u64,
    result: PetitionResult,
) -> ServerOpcodeMessage {
    ServerOpcodeMessage::SMSG_PETITION_SIGN_RESULTS(Box::new(codec::build_petition_sign_results(
        charter, signer, result,
    )))
}

pub(super) fn signatures(petition: &codec::PetitionView) -> ServerOpcodeMessage {
    ServerOpcodeMessage::SMSG_PETITION_SHOW_SIGNATURES(Box::new(
        codec::build_petition_show_signatures(petition),
    ))
}

pub(super) fn query(petition: &codec::PetitionView) -> ServerOpcodeMessage {
    ServerOpcodeMessage::SMSG_PETITION_QUERY_RESPONSE(Box::new(
        codec::build_petition_query_response(petition),
    ))
}

pub(super) fn standing_refusal(refusal: GuildRefusal, name: &str) -> Option<ServerOpcodeMessage> {
    let (command_kind, name, result) = match refusal {
        GuildRefusal::NotAllied => (GuildCommand::Create, "", GuildCommandResult::GuildNotAllied),
        GuildRefusal::AlreadyInGuild => (
            GuildCommand::Invite,
            name,
            GuildCommandResult::AlreadyInGuildS,
        ),
        GuildRefusal::AlreadyInvited => (
            GuildCommand::Invite,
            name,
            GuildCommandResult::AlreadyInvitedToGuildS,
        ),
        _ => return None,
    };
    Some(command(command_kind, name, result))
}

pub(super) fn name_refusal(refusal: GuildRefusal, name: &str) -> Option<ServerOpcodeMessage> {
    Some(command(
        GuildCommand::Create,
        name,
        match refusal {
            GuildRefusal::NameExists => GuildCommandResult::GuildNameExistsS,
            GuildRefusal::NameInvalid => GuildCommandResult::GuildNameInvalid,
            _ => return None,
        },
    ))
}

pub(super) fn purchase_refusal(
    refusal: GuildRefusal,
    npc: u64,
    name: &str,
) -> Option<ServerOpcodeMessage> {
    Some(match refusal {
        GuildRefusal::NotEnoughMoney | GuildRefusal::CharterUnavailable => {
            let (guid, result) = if refusal == GuildRefusal::NotEnoughMoney {
                (npc, BuyResult::NotEnoughMoney)
            } else {
                (0, BuyResult::CantFindItem)
            };
            ServerOpcodeMessage::SMSG_BUY_FAILED(Box::new(SMSG_BUY_FAILED {
                guid: Guid::new(guid),
                item: GUILD_CHARTER_ENTRY,
                result,
            }))
        }
        GuildRefusal::BagsFull => ServerOpcodeMessage::SMSG_INVENTORY_CHANGE_FAILURE(Box::new(
            codec::build_inventory_refusal(lyracore_shared::item::ItemRefusal::InventoryFull, 0, 0),
        )),
        GuildRefusal::CharterLimit => ServerOpcodeMessage::SMSG_INVENTORY_CHANGE_FAILURE(Box::new(
            codec::build_cant_carry_more_of_this(),
        )),
        _ => return name_refusal(refusal, name),
    })
}

pub(super) fn view(ctx: &ReducerContext, charter: u64) -> Option<codec::PetitionView> {
    let petition = ctx
        .db
        .game_guild_petition()
        .charter_item_guid()
        .find(charter)?;
    Some(petition_view(ctx, petition))
}

pub(super) fn query_response(
    ctx: &ReducerContext,
    request: &lyracore_protocol::messages::vanilla::CMSG_PETITION_QUERY,
) -> Option<ServerOpcodeMessage> {
    let petition = ctx
        .db
        .game_guild_petition()
        .petition_id()
        .find(request.guild_id)?;
    Some(query(&petition_view(ctx, petition)))
}

fn petition_view(ctx: &ReducerContext, petition: GuildPetition) -> codec::PetitionView {
    codec::PetitionView {
        petition_id: petition.petition_id,
        charter_item_guid: petition.charter_item_guid,
        owner_guid: petition.owner_guid,
        name: petition.name,
        signers: ctx
            .db
            .game_guild_petition_signature()
            .by_petition()
            .filter(petition.petition_id)
            .map(|signature| signature.signer_guid)
            .collect(),
    }
}

pub(crate) fn event(ctx: &ReducerContext, event: &GuildEvent) {
    if !super::has_world_session(ctx, event.recipient_guid) {
        return;
    }
    if let Some(packet) = event_packet(ctx, event) {
        super::send_to_character(
            ctx,
            event.recipient_guid,
            packet,
            super::EncodeFailure::Panic,
        );
    }
}

pub(super) fn event_packet(
    ctx: &ReducerContext,
    event: &GuildEvent,
) -> Option<ServerOpcodeMessage> {
    match event.kind {
        event_kind::PETITION_OFFERED => {
            view(ctx, event.other_guid).map(|petition| signatures(&petition))
        }
        event_kind::PETITION_CHANGED => {
            view(ctx, event.other_guid).map(|petition| query(&petition))
        }
        event_kind::PETITION_SIGNED => Some(sign_result(
            event.other_guid,
            event.subject_guid,
            PetitionResult::Ok,
        )),
        event_kind::PETITION_ALREADY_SIGNED if event.recipient_guid != event.subject_guid => {
            standing_refusal(GuildRefusal::AlreadyInvited, event.strings.first()?)
        }
        event_kind::PETITION_ALREADY_SIGNED => Some(sign_result(
            event.other_guid,
            event.subject_guid,
            PetitionResult::AlreadySigned,
        )),
        event_kind::PETITION_DECLINED => Some(ServerOpcodeMessage::MSG_PETITION_DECLINE(
            MSG_PETITION_DECLINE {
                petition: Guid::new(event.subject_guid),
            },
        )),
        _ => None,
    }
}

pub(crate) fn charter_opened(ctx: &ReducerContext, petition: &GuildPetition) {
    if crate::peer::world_shard(ctx).is_some() {
        let packet =
            codec::build_charter_petition_values(petition.charter_item_guid, petition.petition_id);
        super::realm_guild::deliver(ctx, petition.owner_guid, vec![packet], None);
        return;
    }
    if let Some(owner) = super::world_session(ctx, petition.owner_guid) {
        charter_values(
            ctx,
            owner.connection_id,
            petition.charter_item_guid,
            petition.petition_id,
        );
    }
}

fn charter_values(ctx: &ReducerContext, connection: ConnectionId, item: u64, petition: u32) {
    let (opcode, body) = codec::build_charter_petition_values(item, petition);
    super::send_raw(ctx, connection, opcode, body, false);
}

pub(super) fn replay(ctx: &ReducerContext, guid: u64, connection: ConnectionId) {
    if crate::peer::realm_shard(ctx).is_some() {
        super::realm_petition::replay(ctx, guid);
        return;
    }
    let petition = ctx.db.game_guild_petition().owner_guid().find(guid);
    for item in ctx
        .db
        .game_item_instance()
        .by_owner_guid()
        .filter(guid)
        .filter(|item| item.entry == GUILD_CHARTER_ENTRY)
        .collect::<Vec<_>>()
    {
        if let Some(petition) = petition
            .as_ref()
            .filter(|petition| petition.charter_item_guid == item.guid)
        {
            charter_values(ctx, connection, item.guid, petition.petition_id);
        } else {
            crate::ItemInstance::delete(ctx, item.guid);
        }
    }
}
