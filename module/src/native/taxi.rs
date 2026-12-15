use lyracore_protocol::{
    codec,
    messages::vanilla::{
        opcodes::{ClientOpcodeMessage, ServerOpcodeMessage},
        DismountResult, MountResult, Vector3d, SMSG_DISMOUNTRESULT, SMSG_MOUNTRESULT,
    },
    world::Packet,
};
use lyracore_shared::constants::taxi_protocol;
use spacetimedb::{ConnectionId, ReducerContext};

use super::{Rollback, Unhandled};
use crate::game_world_entity;
use crate::taxi::TaxiPassengerSpline;
use crate::Refusal;

fn spline_packet(row: &TaxiPassengerSpline) -> Option<Packet> {
    if row.points.is_empty() || !row.points.len().is_multiple_of(3) {
        return None;
    }
    let points = row
        .points
        .chunks_exact(3)
        .map(|point| Vector3d {
            x: point[0],
            y: point[1],
            z: point[2],
        })
        .collect();
    codec::build_taxi_move_raw(
        row.character_guid,
        Vector3d {
            x: row.start_x,
            y: row.start_y,
            z: row.start_z,
        },
        points,
        row.duration_ms,
        row.spline_id,
    )
    .map(|(opcode, body)| Packet { opcode, body })
}

pub(crate) fn spline_changed(ctx: &ReducerContext, row: &TaxiPassengerSpline) {
    if let Some(packet) = spline_packet(row) {
        if let Some(&destination) = row.points.last_chunk::<3>() {
            super::spline::launched(
                ctx,
                row.character_guid,
                row.character_guid,
                row.spline_id,
                destination,
            );
        }
        super::visibility::broadcast(ctx, row.character_guid, packet.opcode, packet.body, false);
    }
}

pub(crate) fn resumed(ctx: &ReducerContext, row: &TaxiPassengerSpline) -> Result<(), String> {
    if let Some(owner) = super::world_session(ctx, row.character_guid) {
        super::send(
            ctx,
            owner.connection_id,
            ServerOpcodeMessage::SMSG_MOUNTRESULT(SMSG_MOUNTRESULT {
                result: MountResult::Ok,
            }),
            false,
        )?;
    }
    spline_changed(ctx, row);
    Ok(())
}

// Player::Mount and Player::Unmount acknowledge ordinary aura changes as well as flights.
pub(crate) fn mount_changed(ctx: &ReducerContext, guid: u64, mounted: bool) {
    if mounted {
        super::send_to_character(
            ctx,
            guid,
            ServerOpcodeMessage::SMSG_MOUNTRESULT(SMSG_MOUNTRESULT {
                result: MountResult::Ok,
            }),
            super::EncodeFailure::Panic,
        );
    } else {
        dismount_result(ctx, guid, DismountResult::Ok);
    }
}

fn dismount_result(
    ctx: &ReducerContext,
    character_guid: u64,
    result: DismountResult,
) -> Option<ConnectionId> {
    let owner = super::world_session(ctx, character_guid)?;
    if let Err(error) = super::send(
        ctx,
        owner.connection_id,
        ServerOpcodeMessage::SMSG_DISMOUNTRESULT(SMSG_DISMOUNTRESULT { result }),
        false,
    ) {
        spacetimedb::log::error!("taxi dismount delivery failed for {character_guid}: {error}");
        super::disconnect(ctx, owner.connection_id);
        return None;
    }
    Some(owner.connection_id)
}

pub(crate) fn aborted(ctx: &ReducerContext, character_guid: u64, mounted: bool) {
    let result = if mounted {
        DismountResult::Ok
    } else {
        DismountResult::NotMounted
    };
    dismount_result(ctx, character_guid, result);
}

pub(crate) fn landed(ctx: &ReducerContext, character_guid: u64) {
    let Some(connection) = dismount_result(ctx, character_guid, DismountResult::Ok) else {
        return;
    };
    if let Err(error) = super::send(
        ctx,
        connection,
        ServerOpcodeMessage::SMSG_CANCEL_COMBAT,
        false,
    ) {
        spacetimedb::log::error!("taxi landing delivery failed for {character_guid}: {error}");
        super::disconnect(ctx, connection);
        return;
    }
    let Some(entity) = ctx.db.game_world_entity().guid().find(character_guid) else {
        return;
    };
    let Some(counter) = super::teleport::begin_landing(ctx, character_guid) else {
        return;
    };
    // The taxi flight keeps the flyer's stored position.
    let stored = crate::world::Position::stored(&entity);
    let correction = codec::build_teleport_ack(
        character_guid,
        counter,
        stored.x,
        stored.y,
        stored.z,
        stored.orientation,
    );
    if let Err(error) = super::send(
        ctx,
        connection,
        ServerOpcodeMessage::MSG_MOVE_TELEPORT_ACK(Box::new(correction)),
        false,
    ) {
        spacetimedb::log::error!("taxi landing correction failed for {character_guid}: {error}");
        super::disconnect(ctx, connection);
    }
}

pub(super) fn create_spline(ctx: &ReducerContext, guid: u64, view: &mut codec::EntityView) {
    if view.unit_flags & lyracore_shared::constants::unit_flags::TAXI_FLIGHT == 0 {
        return;
    }
    if let Some((spline, pose)) = crate::taxi::current_create_spline(ctx, guid) {
        [view.x, view.y, view.z, view.orientation] = pose;
        view.spline = Some(spline);
    }
}

pub(super) fn open(
    ctx: &ReducerContext,
    connection: ConnectionId,
    guid: u64,
    npc: u64,
) -> Result<(), Refusal> {
    super::actor(ctx, guid)?;
    send_reply(ctx, connection, crate::taxi::open_taxi(ctx, guid, npc, 0))
}

pub(super) fn open_menu(
    ctx: &ReducerContext,
    connection: ConnectionId,
    guid: u64,
    npc: u64,
) -> Result<(), Refusal> {
    super::actor(ctx, guid)?;
    send_reply(ctx, connection, crate::taxi::taxi_menu(ctx, guid, npc, 0))
}

pub(super) fn announce_new_path(
    ctx: &ReducerContext,
    connection: ConnectionId,
    npc: u64,
) -> Result<(), String> {
    super::send(
        ctx,
        connection,
        ServerOpcodeMessage::SMSG_NEW_TAXI_PATH,
        false,
    )?;
    super::send(
        ctx,
        connection,
        ServerOpcodeMessage::SMSG_TAXINODE_STATUS(Box::new(codec::build_taxi_node_status(
            codec::TaxiNodeStatusView {
                npc_guid: npc,
                known: true,
            },
        ))),
        false,
    )
}

fn send_reply(
    ctx: &ReducerContext,
    connection: ConnectionId,
    reply: crate::taxi::TaxiServiceReply,
) -> Result<(), Refusal> {
    if !reply.accepted {
        return Ok(());
    }
    if reply.operation == taxi_protocol::REPLY_NEW_PATH {
        return Ok(announce_new_path(ctx, connection, reply.npc_guid)?);
    }
    super::send(
        ctx,
        connection,
        ServerOpcodeMessage::SMSG_SHOWTAXINODES(Box::new(codec::build_show_taxi_nodes(
            &codec::TaxiMapView {
                npc_guid: reply.npc_guid,
                source_client_node_id: reply.source_client_node_id,
                available_client_node_ids: reply.available_client_node_ids,
            },
        ))),
        false,
    )?;
    Ok(())
}

fn activate(
    ctx: &ReducerContext,
    connection: ConnectionId,
    guid: u64,
    npc: u64,
    nodes: &[u32],
) -> Result<(), Rollback> {
    let Some(reply) = crate::taxi::activate_route(ctx, guid, npc, nodes, 0) else {
        return Ok(());
    };
    finish_activation(ctx, connection, guid, reply)
}

pub(crate) fn scripted_activation(
    ctx: &ReducerContext,
    guid: u64,
    reply: crate::taxi::TaxiServiceReply,
) {
    if let Some(session) = super::world_session(ctx, guid) {
        if finish_activation(ctx, session.connection_id, guid, reply).is_err() {
            super::disconnect(ctx, session.connection_id);
        }
    } else if reply.accepted {
        crate::taxi::arm_taxi_flight(ctx, guid);
    }
}

fn finish_activation(
    ctx: &ReducerContext,
    connection: ConnectionId,
    guid: u64,
    reply: crate::taxi::TaxiServiceReply,
) -> Result<(), Rollback> {
    let accepted = reply.accepted && reply.result_code == taxi_protocol::ACTIVATE_OK;
    super::send(
        ctx,
        connection,
        ServerOpcodeMessage::SMSG_ACTIVATETAXIREPLY(codec::build_activate_taxi_reply(
            codec::TaxiActivationResult {
                result_code: reply.result_code,
            },
        )),
        false,
    )?;
    // The ordered feed must deliver the paid reply before the first flight spline.
    if accepted {
        super::send(
            ctx,
            connection,
            ServerOpcodeMessage::SMSG_MOUNTRESULT(SMSG_MOUNTRESULT {
                result: MountResult::Ok,
            }),
            false,
        )?;
        crate::taxi::arm_taxi_flight(ctx, guid);
    }
    Ok(())
}

pub(super) fn receive(
    ctx: &ReducerContext,
    connection: ConnectionId,
    guid: u64,
    message: ClientOpcodeMessage,
) -> Result<(), Unhandled> {
    let handled: Result<(), Rollback> = match message {
        ClientOpcodeMessage::CMSG_TAXINODE_STATUS_QUERY(c) => {
            super::settled_actor(ctx, guid)?;
            let reply = crate::taxi::taxi_node_status(ctx, guid, c.guid.guid(), 0);
            if reply.accepted {
                super::send(
                    ctx,
                    connection,
                    ServerOpcodeMessage::SMSG_TAXINODE_STATUS(Box::new(
                        codec::build_taxi_node_status(codec::TaxiNodeStatusView {
                            npc_guid: reply.npc_guid,
                            known: reply.known,
                        }),
                    )),
                    false,
                )?;
            }
            Ok(())
        }
        ClientOpcodeMessage::CMSG_TAXIQUERYAVAILABLENODES(c) => {
            Ok(open(ctx, connection, guid, c.guid.guid())?)
        }
        ClientOpcodeMessage::CMSG_ACTIVATETAXI(c) => {
            super::available_entity(ctx, guid)?;
            activate(
                ctx,
                connection,
                guid,
                c.guid.guid(),
                &[c.source_node, c.destination_node],
            )
        }
        ClientOpcodeMessage::CMSG_ACTIVATETAXIEXPRESS(c) => {
            super::available_entity(ctx, guid)?;
            activate(ctx, connection, guid, c.guid.guid(), &c.nodes)
        }
        other => return Err(Unhandled::Declined(other)),
    };
    Ok(handled?)
}
