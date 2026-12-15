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

pub(crate) fn event(ctx: &ReducerContext, row: &DuelEvent, duel: &crate::duel::Duel) {
    if let Some(player) = super::world_session(ctx, row.recipient_guid) {
        participant(ctx, player.connection_id, row, duel);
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

// The challenged player has team 1. Send the two units in the arbiter update's order.
fn active_teams(initiator: u64, challenged: u64) -> [(u64, u32); 2] {
    [(initiator, 2), (challenged, 1)]
}

#[test]
fn countdown_assigns_the_recorded_duel_teams_independent_of_guid_order() {
    assert_eq!(active_teams(3, 7), [(3, 2), (7, 1)]);
    assert_eq!(active_teams(7, 3), [(7, 2), (3, 1)]);
}

pub(super) fn flag_create(
    ctx: &ReducerContext,
    duel: &crate::duel::Duel,
) -> Option<codec::ObjectCreate> {
    let Some(template) = ctx
        .db
        .game_gameobject_template()
        .entry()
        .find(duel.flag_entry)
    else {
        spacetimedb::log::warn!("duel {} has no flag template {}", duel.id, duel.flag_entry);
        return None;
    };
    let Some(initiator) = ctx.db.game_world_entity().guid().find(duel.initiator_guid) else {
        return None;
    };
    let flag = codec::GameObjectView {
        guid: duel.client_flag_guid(ctx),
        creator_guid: duel.initiator_guid,
        template_entry: duel.flag_entry,
        x: duel.flag_x,
        y: duel.flag_y,
        z: duel.flag_z,
        orientation: duel.flag_orientation,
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
        size: template.size,
        ..Default::default()
    };
    Some(codec::build_duel_flag(
        &flag,
        initiator.faction_template,
        initiator.level,
    ))
}

fn participant_team(initiator: u64, challenged: u64, state: u8, subject: u64) -> Option<u32> {
    active_teams(initiator, challenged)
        .into_iter()
        .find(|(guid, _)| *guid == subject)
        .map(|(_, team)| {
            if state == crate::duel::state::ACTIVE {
                team
            } else {
                0
            }
        })
}

#[test]
fn duel_create_tracks_the_countdown_and_excludes_bystanders() {
    use crate::duel::state::*;
    assert_eq!(participant_team(3, 7, REQUESTED, 3), Some(0));
    assert_eq!(participant_team(3, 7, COUNTDOWN, 7), Some(0));
    assert_eq!(participant_team(3, 7, ACTIVE, 3), Some(2));
    assert_eq!(participant_team(3, 7, ACTIVE, 7), Some(1));
    assert_eq!(participant_team(3, 7, ACTIVE, 9), None);
}

pub(super) fn player_fields(ctx: &ReducerContext, viewer: u64, subject: u64) -> Option<(u64, u32)> {
    let duel = crate::duel::duel_involving(ctx, viewer)?;
    let team = participant_team(
        duel.initiator_guid,
        duel.challenged_guid,
        duel.state,
        subject,
    )?;
    Some((duel.client_flag_guid(ctx), team))
}

fn participant(
    ctx: &ReducerContext,
    connection: ConnectionId,
    row: &DuelEvent,
    duel: &crate::duel::Duel,
) {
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
            let Some(flag) = flag_create(ctx, duel) else {
                return;
            };
            let create = flag.packet();
            let _packet_id =
                super::send_raw_with_id(ctx, connection, create.opcode, create.body, false);
            #[cfg(feature = "conformance_test_fixture")]
            super::debug::note_create(
                ctx,
                _packet_id,
                duel.flag_guid,
                row.recipient_guid,
                crate::aoi::GAME_OBJECT,
                flag.field_value(codec::update_mask::idx::GAMEOBJECT_TYPE_ID) as u8,
            );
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
            let active = duel.state == crate::duel::state::ACTIVE;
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
