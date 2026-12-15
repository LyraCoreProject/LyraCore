use lyracore_protocol::{codec, messages::vanilla::opcodes::ServerOpcodeMessage};
use spacetimedb::ReducerContext;

use super::Rollback;

pub(super) fn reaction_message(ranks: std::collections::BTreeMap<u32, u8>) -> ServerOpcodeMessage {
    use lyracore_protocol::messages::vanilla::{
        Faction, ForcedReaction, SMSG_SET_FORCED_REACTIONS,
    };
    let reactions = ranks
        .into_iter()
        .filter_map(|(faction, rank)| {
            Some(ForcedReaction {
                faction: Faction::try_from(faction).ok()?,
                reputation_rank: u32::from(rank),
            })
        })
        .collect();
    ServerOpcodeMessage::SMSG_SET_FORCED_REACTIONS(Box::new(SMSG_SET_FORCED_REACTIONS {
        reactions,
    }))
}

pub(crate) fn forced_reactions(
    ctx: &ReducerContext,
    guid: u64,
    ranks: std::collections::BTreeMap<u32, u8>,
) {
    super::send_to_character(
        ctx,
        guid,
        reaction_message(ranks),
        super::EncodeFailure::Panic,
    );
}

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

#[test]
fn ashbringer_sends_the_scarlet_rank_then_clears_the_list() {
    let applied = super::bounded(reaction_message([(56, 7)].into()));
    assert_eq!(applied.opcode, 0x02A5);
    assert_eq!(applied.body, [1, 0, 0, 0, 56, 0, 0, 0, 7, 0, 0, 0]);
    assert_eq!(
        super::bounded(reaction_message(Default::default())).body,
        [0; 4]
    );
}

pub(crate) fn visible(ctx: &ReducerContext, guid: u64, index: i32) {
    super::send_raw_to_character(ctx, guid, 0x0123, index.to_le_bytes().to_vec());
}

pub(crate) fn at_war(ctx: &ReducerContext, guid: u64, index: i32, war: bool) {
    let mut body = index.to_le_bytes().to_vec();
    body.push(if war { 2 } else { 0 });
    super::send_raw_to_character(ctx, guid, 0x0313, body);
}
