use lyracore_protocol::codec;
use spacetimedb::ReducerContext;

use crate::WorldEntity;

pub(crate) fn create(ctx: &ReducerContext, guid: u64) -> Result<codec::ObjectCreate, String> {
    let transport =
        crate::transport::find(ctx, guid).ok_or("AOI Grant refers to missing Transport")?;
    let now_ms = crate::time::now_ms(ctx);
    // ShipTransport::Create relocates the server object but leaves its
    // stationary pose and GAMEOBJECT_POS fields at zero. The client follows
    // the taxi path from progress, including on a boarding refresh.
    Ok(codec::build_transport_create_object(
        &codec::TransportView {
            guid,
            entry: transport.entry,
            faction: super::object::template_query(ctx, transport.entry).map_or(0, |q| q.faction),
            display_id: transport.display_id,
            size: transport.size,
            flags: transport.flags,
            path_progress_ms: crate::transport::path_progress_ms(&transport, now_ms),
            ..Default::default()
        },
    ))
}

pub(super) fn passenger_movement(ctx: &ReducerContext, entity: &WorldEntity) -> Option<Vec<u8>> {
    let passenger = crate::transport::passenger_on_map(ctx, entity)?;
    Some(codec::passenger_movement_bytes(
        entity.movement_flags,
        entity.last_move_ms,
        crate::world::Position::stored(entity).pose(),
        crate::transport::guid(passenger.transport_entry),
        [passenger.x, passenger.y, passenger.z, passenger.orientation],
    ))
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
