use crate::duel::{completion_kind, event_kind};
use lyracore_protocol::{
    codec,
    messages::{
        vanilla::{
            opcodes::{ClientOpcodeMessage, ServerOpcodeMessage},
            DuelWinnerReason, SMSG_DUEL_COMPLETE, SMSG_DUEL_COUNTDOWN, SMSG_DUEL_REQUESTED,
            SMSG_DUEL_WINNER, SMSG_GAMEOBJECT_DESPAWN_ANIM,
        },
        Guid,
    },
};
use spacetimedb::{ConnectionId, ReducerContext};

use super::Unhandled;
use crate::aoi::{game_aoi_grant, WORLD_ENTITY};
use crate::{duel::DuelEvent, game_world_entity, gameobject::game_gameobject_template};

pub(super) fn receive(
    ctx: &ReducerContext,
    guid: u64,
    message: ClientOpcodeMessage,
) -> Result<(), Unhandled> {
    match message {
        ClientOpcodeMessage::CMSG_DUEL_ACCEPTED(request) => {
            super::actor(ctx, guid)?;
            crate::duel::accept_duel(ctx, guid, request.guid.guid());
        }
        ClientOpcodeMessage::CMSG_DUEL_CANCELLED(request) => {
            super::actor(ctx, guid)?;
            crate::duel::cancel_duel(ctx, guid, request.guid.guid());
        }
        other => return Err(Unhandled::Declined(other)),
    }
    Ok(())
}

pub(crate) fn event(ctx: &ReducerContext, row: &DuelEvent, active: bool) {
    if let Some(player) = super::world_session(ctx, row.recipient_guid) {
        participant(ctx, player.connection_id, row, active);
    }
    if row.kind != event_kind::COMPLETE || row.recipient_guid != row.initiator_guid {
        return;
    }
    let Some(winner) = winner(row) else {
        return;
    };
    let packet = super::bounded(ServerOpcodeMessage::SMSG_DUEL_WINNER(Box::new(winner)));
    // DuelComplete broadcasts from the loser. Participants already receive their own copy.
    for grant in ctx
        .db
        .game_aoi_grant()
        .by_subject()
        .filter((WORLD_ENTITY, row.loser_guid))
    {
        if grant.viewer_guid == row.initiator_guid || grant.viewer_guid == row.challenged_guid {
            continue;
        }
        super::send_raw_to_character(ctx, grant.viewer_guid, packet.opcode, packet.body.clone());
    }
}

// UpdateDuelFlag gives team 1 to the first update, the challenged player in duel_response.
fn active_teams(initiator: u64, challenged: u64) -> [(u64, u32); 2] {
    [(challenged, 1), (initiator, 2)]
}

#[test]
fn countdown_assigns_the_recorded_duel_teams_independent_of_guid_order() {
    assert_eq!(active_teams(3, 7), [(7, 1), (3, 2)]);
    assert_eq!(active_teams(7, 3), [(3, 1), (7, 2)]);
}

fn participant(ctx: &ReducerContext, connection: ConnectionId, row: &DuelEvent, active: bool) {
    let send = |message| {
        let packet = super::bounded(message);
        super::send_raw(ctx, connection, packet.opcode, packet.body, false);
    };
    let values = |guid, arbiter, team| {
        let (opcode, body) = codec::build_duel_player_values(guid, arbiter, team);
        super::send_raw(ctx, connection, opcode, body, false);
    };
    match row.kind {
        event_kind::REQUESTED => {
            let Some(template) = ctx
                .db
                .game_gameobject_template()
                .entry()
                .find(row.flag_entry)
            else {
                spacetimedb::log::warn!(
                    "duel {} has no flag template {}",
                    row.duel_id,
                    row.flag_entry
                );
                return;
            };
            let Some(initiator) = ctx.db.game_world_entity().guid().find(row.initiator_guid) else {
                return;
            };
            let flag = codec::GameObjectView {
                guid: row.flag_guid,
                creator_guid: row.initiator_guid,
                template_entry: row.flag_entry,
                x: row.flag_x,
                y: row.flag_y,
                z: row.flag_z,
                orientation: row.flag_orientation,
                state: 1,
                flags: template.flags,
                type_id: template.type_id,
                display_id: template.display_id,
                rotation_0: 0.0,
                rotation_1: 0.0,
                rotation_2: 0.0,
                rotation_3: 0.0,
                animation_progress: None,
                art_kit: 0,
                size: 1.0,
            };
            let create =
                codec::build_duel_flag(&flag, initiator.faction_template, initiator.level).packet();
            super::send_raw(ctx, connection, create.opcode, create.body, false);
            values(row.initiator_guid, Some(row.flag_guid), None);
            values(row.challenged_guid, Some(row.flag_guid), None);
            send(ServerOpcodeMessage::SMSG_DUEL_REQUESTED(Box::new(
                SMSG_DUEL_REQUESTED {
                    // Vanilla uses the field named initiator for the arbiter GameObject.
                    initiator: Guid::new(row.flag_guid),
                    target: Guid::new(row.initiator_guid),
                },
            )));
        }
        event_kind::COUNTDOWN => {
            send(ServerOpcodeMessage::SMSG_DUEL_COUNTDOWN(
                SMSG_DUEL_COUNTDOWN {
                    // The binding writes seconds; the client reads this field as milliseconds.
                    time: std::time::Duration::from_secs(3_000),
                },
            ));
        }
        event_kind::ACTIVE => {
            for (guid, team) in active_teams(row.initiator_guid, row.challenged_guid) {
                values(guid, None, Some(team));
            }
        }
        event_kind::OUT_OF_BOUNDS => send(ServerOpcodeMessage::SMSG_DUEL_OUTOFBOUNDS),
        event_kind::IN_BOUNDS => send(ServerOpcodeMessage::SMSG_DUEL_INBOUNDS),
        event_kind::COMPLETE => {
            send(ServerOpcodeMessage::SMSG_DUEL_COMPLETE(
                SMSG_DUEL_COMPLETE {
                    ended_without_interruption: row.completion_kind != completion_kind::INTERRUPTED,
                },
            ));
            if let Some(winner) = winner(row) {
                send(ServerOpcodeMessage::SMSG_DUEL_WINNER(Box::new(winner)));
            }
            send(ServerOpcodeMessage::SMSG_GAMEOBJECT_DESPAWN_ANIM(
                SMSG_GAMEOBJECT_DESPAWN_ANIM {
                    guid: Guid::new(row.flag_guid),
                },
            ));
            values(row.initiator_guid, Some(0), active.then_some(0));
            values(row.challenged_guid, Some(0), active.then_some(0));
            send(ServerOpcodeMessage::SMSG_DESTROY_OBJECT(
                codec::build_destroy_object(row.flag_guid),
            ));
        }
        _ => spacetimedb::log::warn!("unknown duel {} event kind {}", row.duel_id, row.kind),
    }
}

fn winner(row: &DuelEvent) -> Option<SMSG_DUEL_WINNER> {
    if row.winner_guid == 0
        || row.loser_guid == 0
        || row.winner_name.is_empty()
        || row.loser_name.is_empty()
    {
        return None;
    }
    let reason = match row.completion_kind {
        completion_kind::WON => DuelWinnerReason::Won,
        completion_kind::FLED => DuelWinnerReason::Fled,
        _ => return None,
    };
    Some(SMSG_DUEL_WINNER {
        reason,
        // The first CString carries the winner despite its opponent_name field name.
        opponent_name: row.winner_name.clone(),
        initiator_name: row.loser_name.clone(),
    })
}
