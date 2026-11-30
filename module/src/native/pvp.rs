use lyracore_protocol::codec;
use lyracore_protocol::messages::vanilla::opcodes::ClientOpcodeMessage;
use spacetimedb::ReducerContext;

use super::Unhandled;

pub(super) fn receive(
    ctx: &ReducerContext,
    guid: u64,
    message: ClientOpcodeMessage,
) -> Result<(), Unhandled> {
    match message {
        ClientOpcodeMessage::CMSG_TOGGLE_PVP(request) => {
            super::available_entity(ctx, guid)?;
            crate::pvp::toggle(ctx, guid, request.set.map(|set| set.enable_pvp));
            Ok(())
        }
        ClientOpcodeMessage::MSG_INSPECT_HONOR_STATS(request) => {
            let inspector = super::available_entity(ctx, guid)?;
            inspect_honor(ctx, inspector, request.guid.guid());
            Ok(())
        }
        message => Err(Unhandled::Declined(message)),
    }
}

/// As vmangos `HandleInspectHonorStatsOpcode`, a refused inspect gets no answer.
fn inspect_honor(ctx: &ReducerContext, inspector: crate::WorldEntity, target_guid: u64) {
    let inspector_guid = inspector.guid;
    if crate::inspect::apply_inspect(ctx, inspector, target_guid).is_err() {
        return;
    }
    let (opcode, body) =
        codec::build_inspect_honor_stats(target_guid, &crate::honor::view(ctx, target_guid));
    super::send_raw_to_character(ctx, inspector_guid, opcode, body);
}

/// The owner's Honor tab fields; PLAYER_FIELD_BYTES also holds the combo points, so they go along.
pub(crate) fn honor_changed(ctx: &ReducerContext, guid: u64, honor: &codec::HonorView) {
    let combo_points = crate::combo::held_points(ctx, guid).min(crate::combo::MAX_COMBO) as u8;
    let (opcode, body) = codec::build_honor_values(guid, honor, combo_points);
    super::send_raw_to_character(ctx, guid, opcode, body);
}

/// SMSG_PVP_CREDIT: the combat log line of one kill's honor.
pub(crate) fn credit(ctx: &ReducerContext, guid: u64, honor: i32, victim_guid: u64, rank: u8) {
    let (opcode, body) = codec::build_pvp_credit(honor, victim_guid, u32::from(rank));
    super::send_raw_to_character(ctx, guid, opcode, body);
}
