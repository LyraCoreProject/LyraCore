use lyracore_protocol::{
    codec,
    messages::vanilla::{
        opcodes::{ClientOpcodeMessage, ServerOpcodeMessage},
        SMSG_NOTIFICATION,
    },
};
use spacetimedb::{ConnectionId, ReducerContext, SpacetimeType};

use super::{game_native_player, transfer::Departure, NativePlayer, NativeWorldConnection};
use crate::{game_character, game_world_entity, peer::OversizedMessage, world::TeleportEvent};

const NEAR_ACK_TIMEOUT_MICROS: i64 = 20_000_000;

#[derive(SpacetimeType, Clone, Copy, PartialEq, Eq)]
pub enum NativeTeleport {
    Near { counter: u32 },
    WorldPort,
    TaxiLanding { counter: u32 },
}

#[derive(SpacetimeType, Clone, Copy)]
pub struct NativeTeleportOrigin {
    pub map_id: u32,
    pub instance_id: u64,
    pub zone_id: u32,
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub orientation: f32,
}

pub(crate) fn area_trigger_refused(ctx: &ReducerContext, guid: u64, map: u32) {
    let Some(player) = super::world_session(ctx, guid) else {
        return;
    };
    if crate::instance::is_dungeon_map(map) {
        super::instance_shard::notice(ctx, player.connection_id);
        return;
    }
    let notice = SMSG_NOTIFICATION {
        notification: "Unable to travel there. Please try again.".into(),
    };
    let _ = super::send(
        ctx,
        player.connection_id,
        ServerOpcodeMessage::SMSG_NOTIFICATION(Box::new(notice)),
        false,
    );
}

fn closing_departure(
    teleport: Option<NativeTeleport>,
    begin: impl FnOnce() -> Result<Departure, String>,
) -> Result<Departure, String> {
    match teleport {
        Some(NativeTeleport::WorldPort) => begin(),
        _ => Ok(Departure::Local),
    }
}

// A closing socket can no longer acknowledge its far teleport. Start the same
// transfer while proof still exists. Release will find the connection gone and
// leave the imported Character offline on the destination.
pub(super) fn finish_on_close(ctx: &ReducerContext, connection: &NativeWorldConnection) {
    let Some(player) = ctx
        .db
        .game_native_player()
        .connection_id()
        .find(connection.connection_id)
    else {
        return;
    };
    let guid = player.character_guid;
    match closing_departure(player.teleport, || {
        super::transfer::begin(ctx, connection, &player)
    }) {
        Ok(Departure::Started | Departure::Local) => {}
        Ok(Departure::TooLarge(_)) => restore_origin(ctx, guid, player.teleport_origin),
        Err(reason) => {
            spacetimedb::log::warn!("closing World Port for {guid} failed: {reason}");
            if !crate::transfer::is_in_transit(ctx, guid) {
                restore_origin(ctx, guid, player.teleport_origin);
            }
        }
    }
}

pub(super) fn restore_origin(
    ctx: &ReducerContext,
    guid: u64,
    origin: Option<NativeTeleportOrigin>,
) {
    let (Some(origin), Some(mut character)) =
        (origin, crate::helpers::character_by_guid(ctx, guid))
    else {
        return;
    };
    if super::directory::transfer_destination(
        ctx,
        guid,
        character.map_id,
        character.pending_instance_id,
    )
    .is_none()
    {
        return;
    }
    character.map_id = origin.map_id;
    character.pending_instance_id = origin.instance_id;
    character.zone_id = origin.zone_id;
    character.x = origin.x;
    character.y = origin.y;
    character.z = origin.z;
    character.orientation = origin.orientation;
    ctx.db.game_character().guid().update(character);
}

pub(crate) struct DepartureView {
    counter: Option<u32>,
    transports: Vec<u64>,
}

pub(crate) fn begin(ctx: &ReducerContext, guid: u64, cross_map: bool) -> DepartureView {
    use crate::aoi::{game_aoi_grant, TRANSPORT};
    let counter = begin_move(ctx, guid, cross_map, |counter| NativeTeleport::Near {
        counter,
    });
    // WorldEntity::delete drops the viewer's grants before NEW_WORLD.
    let mut transports = Vec::new();
    if cross_map && counter.is_some() {
        for grant in ctx.db.game_aoi_grant().by_viewer().filter(guid) {
            if grant.layer == TRANSPORT || grant.elevator {
                transports.push(super::object::client_id(ctx, grant.entity_guid));
            }
        }
    }
    DepartureView {
        counter,
        transports,
    }
}

pub(super) fn begin_landing(ctx: &ReducerContext, guid: u64) -> Option<u32> {
    begin_move(ctx, guid, false, |counter| NativeTeleport::TaxiLanding {
        counter,
    })
}

fn begin_move(
    ctx: &ReducerContext,
    guid: u64,
    cross_map: bool,
    near: impl FnOnce(u32) -> NativeTeleport,
) -> Option<u32> {
    let mut player = super::world_session(ctx, guid)?;
    player.pending_spline = None;
    player.movement_tail = None;
    player.teleport_origin = cross_map
        .then(|| ctx.db.game_world_entity().guid().find(guid))
        .flatten()
        .map(|entity| (crate::world::Position::stored(&entity), entity))
        .map(|(at, entity)| NativeTeleportOrigin {
            map_id: entity.map_id,
            instance_id: entity.instance_id,
            zone_id: entity.zone_id,
            x: at.x,
            y: at.y,
            z: at.z,
            orientation: at.orientation,
        });
    player.teleport_counter = player
        .movement_orders
        .get_or_insert_default()
        .teleport(cross_map);
    player.teleport_started_micros = crate::time::now(ctx).to_micros_since_unix_epoch();
    player.teleport = Some(if cross_map {
        super::clear_audience(ctx, player.connection_id);
        NativeTeleport::WorldPort
    } else {
        near(player.teleport_counter)
    });
    player.gossip_menu = None;
    let counter = player.teleport_counter;
    let connection_id = player.connection_id;
    schedule_ack(&mut player);
    ctx.db.game_native_player().connection_id().update(player);
    super::motion_permit::withdraw(ctx, connection_id);
    Some(counter)
}

pub(crate) fn changed(
    ctx: &ReducerContext,
    event: &TeleportEvent,
    mut departure: DepartureView,
    aboard: Option<&crate::transport::Aboard>,
) {
    let Some(player) = super::world_session(ctx, event.mover_guid) else {
        return;
    };
    if departure.counter != Some(player.teleport_counter) {
        return;
    }
    let messages = if let Some(aboard) = aboard {
        let passenger = &aboard.passenger;
        codec::build_cross_map_teleport(
            event.map_id,
            passenger.x,
            passenger.y,
            passenger.z,
            passenger.orientation,
            Some(codec::TransportCrossing {
                entry: passenger.transport_entry,
                from_map_id: aboard.from_map_id,
            }),
        )
        .map(Vec::from)
    } else if event.cross_map {
        codec::build_cross_map_teleport(
            event.map_id,
            event.x,
            event.y,
            event.z,
            event.orientation,
            None,
        )
        .map(Vec::from)
    } else {
        Ok(vec![ServerOpcodeMessage::MSG_MOVE_TELEPORT_ACK(Box::new(
            codec::build_teleport_ack(
                event.mover_guid,
                player.teleport_counter,
                event.x,
                event.y,
                event.z,
                event.orientation,
            ),
        ))])
    };
    let far = event.cross_map || aboard.is_some();
    let result = messages
        .map_err(|error| error.to_string())
        .and_then(|messages| {
            // Map::SendRemoveTransports runs after TRANSFER_PENDING, before NEW_WORLD.
            if let Some(crossing) = aboard {
                let carrier = crate::transport::guid(crossing.passenger.transport_entry);
                departure.transports.retain(|&guid| guid != carrier);
            }
            for message in teleport_messages(far, messages) {
                if matches!(message, ServerOpcodeMessage::SMSG_NEW_WORLD(_)) {
                    for batch in departure.transports.chunks(3000) {
                        let packet = codec::UpdateObject::new().remove_transports(batch).packet();
                        super::send_raw(
                            ctx,
                            player.connection_id,
                            packet.opcode,
                            packet.body,
                            false,
                        );
                    }
                }
                super::send(ctx, player.connection_id, message, false)?;
            }
            if far {
                saved_instances(ctx, player.connection_id, event.mover_guid);
            }
            Ok(())
        });
    if let Err(error) = result {
        spacetimedb::log::error!("native teleport failed for {}: {error}", event.mover_guid);
        super::disconnect(ctx, player.connection_id);
    }
}

fn teleport_messages(
    far: bool,
    messages: Vec<ServerOpcodeMessage>,
) -> impl Iterator<Item = ServerOpcodeMessage> {
    far.then_some(ServerOpcodeMessage::SMSG_CANCEL_COMBAT)
        .into_iter()
        .chain(messages)
}

#[test]
fn stockade_crossings_cancel_combat_once_before_transfer_pending() {
    use ServerOpcodeMessage::*;
    for map in [34, 0] {
        let messages = codec::build_cross_map_teleport(map, 0.0, 0.0, 0.0, 0.0, None).unwrap();
        let packets: Vec<_> = teleport_messages(true, messages.into()).collect();
        assert!(matches!(
            packets.as_slice(),
            [
                SMSG_CANCEL_COMBAT,
                SMSG_TRANSFER_PENDING(_),
                SMSG_NEW_WORLD(_)
            ]
        ));
    }
    assert_eq!(teleport_messages(false, Vec::new()).count(), 0);
}

/// vmangos `Player::SendSavedInstances`, which follows `SMSG_NEW_WORLD`: whether the Character is
/// saved to a raid, then each saved map.
pub(super) fn saved_instances(ctx: &ReducerContext, connection_id: ConnectionId, guid: u64) {
    let mut maps: Vec<u32> = crate::raid_lockout::locked_runs(ctx, guid)
        .into_iter()
        .map(|(map, _)| map)
        .collect();
    maps.sort_unstable();
    super::send_raw(
        ctx,
        connection_id,
        codec::SMSG_UPDATE_INSTANCE_OWNERSHIP_OPCODE,
        u32::from(!maps.is_empty()).to_le_bytes().to_vec(),
        false,
    );
    for map in maps {
        super::send_raw(
            ctx,
            connection_id,
            codec::SMSG_UPDATE_LAST_INSTANCE_OPCODE,
            map.to_le_bytes().to_vec(),
            false,
        );
    }
}

pub(super) fn acknowledge(
    ctx: &ReducerContext,
    connection: NativeWorldConnection,
    player: NativePlayer,
    opcode: u32,
    body: &[u8],
) -> Result<(), String> {
    let message =
        lyracore_protocol::world::decode(opcode, body).map_err(|error| error.to_string())?;
    match (message, player.teleport) {
        (
            ClientOpcodeMessage::MSG_MOVE_TELEPORT_ACK(ack),
            Some(NativeTeleport::Near { counter } | NativeTeleport::TaxiLanding { counter }),
        ) if ack.guid.guid() == player.character_guid => {
            if ack.movement_counter != counter {
                spacetimedb::log::warn!(
                    "near teleport for {} expected counter {counter}, received {}",
                    player.character_guid,
                    ack.movement_counter
                );
            }
            finish_near(ctx, player, counter, false).map(|_| ())
        }
        (ClientOpcodeMessage::MSG_MOVE_WORLDPORT_ACK, Some(NativeTeleport::WorldPort)) => {
            match super::transfer::begin(ctx, &connection, &player)? {
                Departure::Started => return Ok(()),
                Departure::TooLarge(too_large) => return turn_back(ctx, &player, too_large),
                Departure::Local => {}
            }
            // Rebuild without a recipient; a Passenger's Transport, then self CREATE, precede AOI.
            ctx.db
                .game_native_player()
                .connection_id()
                .delete(player.connection_id);
            super::world::enter_character(
                ctx,
                connection,
                player.account_id,
                player.character_guid,
                crate::character::WorldEntry::WorldPort,
                player.teleport_counter,
                Some(player.zone_id),
            )
        }
        _ => Ok(()),
    }
}

/// Sends a Character whose Transfer is too large back to where its World Port began, as vmangos
/// does after a far teleport fails, and says why; a Passenger goes ashore instead. The next
/// acknowledgement enters it on this Shard.
fn turn_back(
    ctx: &ReducerContext,
    player: &NativePlayer,
    too_large: OversizedMessage,
) -> Result<(), String> {
    let guid = player.character_guid;
    spacetimedb::log::warn!(
        "Character {guid} stays on this Shard, its Transfer refused: {too_large}"
    );
    let origin = player
        .teleport_origin
        .ok_or("a World Port to another Shard has no origin")?;
    restore_origin(ctx, guid, Some(origin));
    let mut landing = [origin.x, origin.y, origin.z, origin.orientation];
    if crate::transport::passenger(ctx, guid).is_some() {
        crate::transport::leave(ctx, guid);
        crate::transport::forget_saved(ctx, guid);
        if let (Some(ground), Some(mut character)) = (
            crate::transport::ashore(ctx, guid, origin.map_id),
            crate::helpers::character_by_guid(ctx, guid),
        ) {
            landing = [ground.x, ground.y, ground.z, ground.o];
            character.x = ground.x;
            character.y = ground.y;
            character.z = ground.z;
            character.orientation = ground.o;
            ctx.db.game_character().guid().update(character);
        }
    }
    let [x, y, z, orientation] = landing;
    let load = codec::build_cross_map_teleport(origin.map_id, x, y, z, orientation, None)
        .map_err(|error| error.to_string())?;
    for message in load {
        super::send(ctx, player.connection_id, message, false)?;
    }
    too_large_to_travel(ctx, guid);
    Ok(())
}

/// Tells a Character in a World Session that it is too large to move to another Shard.
pub(crate) fn too_large_to_travel(ctx: &ReducerContext, guid: u64) {
    let Some(player) = super::world_session(ctx, guid) else {
        return;
    };
    let _ = super::send(ctx, player.connection_id, too_large_notice(), false);
}

/// The system message that tells a Character it is too large to move to another Shard.
pub(super) fn too_large_notice() -> ServerOpcodeMessage {
    ServerOpcodeMessage::SMSG_MESSAGECHAT(Box::new(codec::build_gm_system_message(
        TOO_LARGE_TO_TRAVEL.into(),
    )))
}

const TOO_LARGE_TO_TRAVEL: &str =
    "Unable to travel there: this character holds too much to move to that part of the world. \
     Deleting mail or items may help.";

fn finish_near(
    ctx: &ReducerContext,
    mut player: NativePlayer,
    counter: u32,
    send_heartbeat: bool,
) -> Result<NativePlayer, String> {
    let entity = ctx
        .db
        .game_world_entity()
        .guid()
        .find(player.character_guid)
        .ok_or("teleport mover is missing")?;
    // The teleport wrote its destination as the stored position.
    let landed = crate::world::Position::stored(&entity);
    let mut destination = codec::build_teleport_ack(
        entity.guid,
        counter,
        landed.x,
        landed.y,
        landed.z,
        landed.orientation,
    );
    // vmangos stamps the movement it sends with its own clock.
    destination.info.timestamp = crate::time::now_ms_u32(ctx);
    let mut packet = lyracore_protocol::world::encode(&ServerOpcodeMessage::MSG_MOVE_TELEPORT_ACK(
        Box::new(destination),
    ))
    .map_err(|error| error.to_string())?;
    let counter_offset = 1 + packet.body[0].count_ones() as usize;
    packet.body.drain(counter_offset..counter_offset + 4);
    crate::breath::update_environment(ctx, &entity);
    crate::pvp::recheck_zone(ctx, entity.guid);
    let taxi_landing = matches!(player.teleport, Some(NativeTeleport::TaxiLanding { .. }));
    // The final spline relocation and begin_landing share one Realm clock tick.
    let landing_ms = (player.teleport_started_micros.max(0) / 1000) as u32;
    player.teleport = None;
    player.teleport_started_micros = 0;
    let connection_id = player.connection_id;
    schedule_ack(&mut player);
    ctx.db.game_native_player().connection_id().update(player);
    if send_heartbeat {
        super::send_raw(
            ctx,
            connection_id,
            lyracore_shared::opcodes::movement::MSG_MOVE_HEARTBEAT as u16,
            packet.body.clone(),
            false,
        );
    }
    // MSG_MOVE_TELEPORT has packed GUID and MovementInfo without an acknowledgement counter.
    // vmangos `ExecuteTeleportNear` sends it before and after it relocates the mover.
    let mut before = packet.body.clone();
    if taxi_landing {
        // After the packed GUID, MovementInfo starts with flags and then the timestamp.
        before[counter_offset + 4..counter_offset + 8].copy_from_slice(&landing_ms.to_le_bytes());
    }
    for body in [before, packet.body] {
        super::visibility::broadcast(
            ctx,
            entity.guid,
            codec::MSG_MOVE_TELEPORT_OPCODE,
            body,
            true,
        );
    }
    // Flight finalization already cast Honorless Target. The landing TeleportTo
    // schedules it independently for the completion of the near teleport.
    if crate::spell::scheduler::finish_delayed_resurrection(ctx, entity.guid) || taxi_landing {
        crate::pvp::landed(ctx, entity.guid);
    }
    ctx.db
        .game_native_player()
        .connection_id()
        .find(connection_id)
        .ok_or_else(|| "teleport World Session is missing".to_string())
}

pub(super) fn expire(ctx: &ReducerContext, player: NativePlayer) -> Result<NativePlayer, String> {
    let Some(NativeTeleport::Near { counter } | NativeTeleport::TaxiLanding { counter }) =
        player.teleport
    else {
        return Ok(player);
    };
    if crate::time::now(ctx)
        .to_micros_since_unix_epoch()
        .saturating_sub(player.teleport_started_micros)
        < NEAR_ACK_TIMEOUT_MICROS
    {
        return Ok(player);
    }
    spacetimedb::log::warn!(
        "near teleport acknowledgement expired for {} at counter {counter}",
        player.character_guid
    );
    finish_near(ctx, player, counter, true)
}

pub(super) fn schedule_ack(player: &mut NativePlayer) {
    let teleport = match player.teleport {
        Some(NativeTeleport::WorldPort) => {
            player.ack_due_micros = u64::MAX;
            return;
        }
        Some(_) => player
            .teleport_started_micros
            .saturating_add(NEAR_ACK_TIMEOUT_MICROS)
            .max(0) as u64,
        None => u64::MAX,
    };
    let order = player.movement_orders.as_ref().map_or(u64::MAX, |orders| {
        orders.due_micros(player.teleport.is_some())
    });
    player.ack_due_micros = teleport.min(order);
}

crate::game_tick_pass!(fn expire_near_teleports_pass(ctx) {
    let now = crate::time::now_micros(ctx);
    let players = ctx.db.game_native_player();
    for mut player in players.by_ack().filter(..=now) {
        super::movement_orders::expire(ctx, &mut player);
        let connection_id = player.connection_id;
        match expire(ctx, player) {
            // A consumed order may leave an early wakeup. Recheck the current
            // head here instead of maintaining the index on every ACK.
            Ok(mut player) if player.ack_due_micros <= now => {
                schedule_ack(&mut player);
                players.connection_id().update(player);
            }
            Ok(_) => {}
            Err(error) => {
                spacetimedb::log::error!("near teleport expiry failed for {connection_id:?}: {error}");
                super::disconnect(ctx, connection_id);
            }
        }
    }
});

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closing_before_worldport_ack_starts_the_pending_transfer_only() {
        assert!(matches!(
            closing_departure(Some(NativeTeleport::WorldPort), || Ok(Departure::Started)),
            Ok(Departure::Started)
        ));
        for pending in [
            None,
            Some(NativeTeleport::Near { counter: 1 }),
            Some(NativeTeleport::TaxiLanding { counter: 1 }),
        ] {
            assert!(matches!(
                closing_departure(pending, || panic!("unexpected transfer")),
                Ok(Departure::Local)
            ));
        }
    }
}
