use lyracore_protocol::{codec, messages::vanilla::opcodes::ServerOpcodeMessage};
use spacetimedb::ReducerContext;

use super::Rollback;

pub(crate) fn standings_changed(ctx: &ReducerContext, guid: u64, standings: &[(i32, i32)]) {
    let slots: Vec<(u32, i32)> = standings
        .iter()
        .filter(|(index, _)| (0..64).contains(index))
        .map(|&(index, standing)| (index as u32, standing))
        .collect();
    if slots.is_empty() {
        return;
    }
    let (opcode, body) = codec::build_set_faction_standing_raw(&slots);
    super::send_raw_to_character(ctx, guid, opcode, body);
}

pub(crate) fn watched_faction(ctx: &ReducerContext, guid: u64, index: i32) {
    let (opcode, body) = codec::build_watched_faction_values(guid, index);
    super::send_raw_to_character(ctx, guid, opcode, body);
}

pub(super) fn receive(
    ctx: &ReducerContext,
    guid: u64,
    opcode: u32,
    body: &[u8],
) -> Result<(), Rollback> {
    let result = match opcode {
        codec::CMSG_SET_FACTION_ATWAR_OPCODE => {
            if body.len() != 5 || body[4] > 1 {
                return Err("invalid faction at-war request".into());
            }
            let index =
                u32::from_le_bytes(body[..4].try_into().expect("checked faction index length"));
            super::settled_actor(ctx, guid)
                .map_err(String::from)
                .map(|actor| {
                    crate::reputation::apply_set_faction_at_war(ctx, actor, index, body[4] != 0)
                })
        }
        codec::CMSG_SET_FACTION_INACTIVE_OPCODE => {
            if body.len() != 5 || body[4] > 1 {
                return Err("invalid faction inactive request".into());
            }
            let index =
                u32::from_le_bytes(body[..4].try_into().expect("checked faction index length"));
            super::available_character(ctx, guid)
                .map_err(String::from)
                .map(|_| {
                    crate::reputation::apply_set_faction_inactive(ctx, guid, index, body[4] != 0)
                })
        }
        codec::CMSG_SET_WATCHED_FACTION_OPCODE => {
            let index = i32::from_le_bytes(
                body.try_into()
                    .map_err(|_| "invalid watched faction request")?,
            );
            super::settled_actor(ctx, guid)
                .map_err(String::from)
                .and_then(|_| crate::reputation::apply_set_watched_faction(ctx, guid, index))
        }
        _ => return Err("invalid reputation opcode".into()),
    };
    result.map_err(|reason| {
        Rollback::reply(
            ServerOpcodeMessage::SMSG_MESSAGECHAT(Box::new(codec::build_gm_system_message(
                reason.clone(),
            ))),
            reason,
        )
    })
}
