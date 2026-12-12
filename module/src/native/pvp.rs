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

/// Sends a Character with a World Session its Honor tab; `honor` is not read without one.
pub(crate) fn honor_changed(
    ctx: &ReducerContext,
    guid: u64,
    honor: impl FnOnce() -> codec::HonorView,
) {
    let Some(owner) = super::world_session(ctx, guid) else {
        return;
    };
    let honor = honor();
    let mut bytes = super::logout::held_player_field_bytes(ctx, guid);
    bytes.highest_honor_rank = honor.highest_rank;
    let (opcode, body) = codec::build_honor_values_with_bytes(guid, &honor, bytes);
    super::send_raw(ctx, owner.connection_id, opcode, body, false);
}

/// SMSG_PVP_CREDIT: the combat log line of one kill's honor.
pub(crate) fn credit(ctx: &ReducerContext, guid: u64, honor: i32, victim_guid: u64, rank: u8) {
    let (opcode, body) = codec::build_pvp_credit(honor, victim_guid, u32::from(rank));
    super::send_raw_to_character(ctx, guid, opcode, body);
}
