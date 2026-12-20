use lyracore_protocol::codec;
use spacetimedb::ReducerContext;

use crate::WorldEntity;

pub(crate) fn create(ctx: &ReducerContext, guid: u64) -> Result<codec::ObjectCreate, String> {
    let transport =
        crate::transport::find(ctx, guid).ok_or("AOI Grant refers to missing Transport")?;
    let now_ms = crate::time::now_ms(ctx);
    // GameObject::GetStationaryO returns the live heading for a ship.
    let pose = crate::transport::pose(ctx, &transport, now_ms);
    Ok(codec::build_transport_create_object(
        &codec::TransportView {
            guid,
            entry: transport.entry,
            faction: super::object::template_query(ctx, transport.entry).map_or(0, |q| q.faction),
            display_id: transport.display_id,
            size: transport.size,
            flags: transport.flags,
            path_progress_ms: crate::transport::path_progress_ms(&transport, now_ms),
            orientation: pose.map_or(0.0, |pose| pose.orientation),
        },
    ))
}

pub(super) struct PassengerMovement {
    pub(super) elevator: Option<u64>,
    pub(super) bytes: Vec<u8>,
}

impl PassengerMovement {
    pub(super) fn visible_to(&self, ctx: &ReducerContext, viewer: u64) -> bool {
        use crate::aoi::{game_aoi_grant, GAME_OBJECT};
        self.elevator.is_none_or(|id| {
            ctx.db
                .game_aoi_grant()
                .by_viewer()
                .filter((viewer, GAME_OBJECT, id))
                .any(|grant| grant.elevator)
        })
    }
}

pub(super) fn create_movement(
    ctx: &ReducerContext,
    entity: &WorldEntity,
) -> Option<PassengerMovement> {
    let (elevator, wire, offset) = if let Some(ship) =
        crate::transport::passenger_on_map(ctx, entity)
    {
        (
            None,
            crate::transport::guid(ship.transport_entry),
            [ship.x, ship.y, ship.z, ship.orientation],
        )
    } else {
        if !entity.is_player()
            || entity.movement_flags & lyracore_shared::movement_flags::ON_TRANSPORT == 0
        {
            return None;
        }
        let (rider, object) =
            crate::transport::elevator_on_map(ctx, entity.guid, entity.map_id, entity.instance_id)?;
        (
            Some(rider.elevator),
            crate::gameobject::script::client_id_for_type(ctx, &object, true),
            rider.offset(),
        )
    };
    Some(PassengerMovement {
        elevator,
        bytes: codec::passenger_movement_bytes(
            entity.movement_flags,
            entity.last_move_ms,
            crate::world::Position::stored(entity).pose(),
            wire,
            offset,
        ),
    })
}

pub(super) fn passenger_movement(ctx: &ReducerContext, entity: &WorldEntity) -> Option<Vec<u8>> {
    create_movement(ctx, entity).map(|m| m.bytes)
}

/// Refresh only the rider's client. The AOI grant remains in force throughout.
pub(super) fn refresh(ctx: &ReducerContext, viewer: u64, mover: u64) {
    use crate::aoi::game_aoi_grant;
    let Some(passenger) = crate::transport::passenger(ctx, mover) else {
        return;
    };
    let carrier = crate::transport::guid(passenger.transport_entry);
    if ctx
        .db
        .game_aoi_grant()
        .by_viewer()
        .filter((viewer, crate::aoi::TRANSPORT, carrier))
        .next()
        .is_some()
    {
        let Ok(mut ship) = create(ctx, carrier) else {
            // The carrier disappeared since boarding. Retire only existing grants.
            spacetimedb::log::warn!(
                "Missing transport {} during boarding refresh",
                passenger.transport_entry
            );
            crate::aoi::remove_subject(ctx, crate::aoi::TRANSPORT, carrier);
            return;
        };
        ship.set_freshness(codec::CreateFreshness::Known);
        super::send_packets_to_character(
            ctx,
            viewer,
            [
                codec::UpdateObject::new().out_of_range(carrier).packet(),
                ship.packet(),
            ],
        );
    }
}
