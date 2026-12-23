use lyracore_protocol::{
    codec,
    messages::vanilla::{
        opcodes::{ClientOpcodeMessage, ServerOpcodeMessage},
        SMSG_SPIRIT_HEALER_CONFIRM,
    },
};
use lyracore_shared::constants::player_flags::{HIDE_CLOAK, HIDE_HELM};
use spacetimedb::{ConnectionId, ReducerContext};

use super::Unhandled;
use crate::corpse::reclaim_time;
use crate::{game_corpse, game_world_entity, Corpse};
use crate::{game_resurrect_request, game_self_resurrect_option, ResurrectRequest};

pub(crate) fn skinned(ctx: &ReducerContext, guid: u64) {
    super::send_to_character(
        ctx,
        guid,
        ServerOpcodeMessage::SMSG_PLAYER_SKINNED(
            lyracore_protocol::messages::vanilla::SMSG_PLAYER_SKINNED {
                spirit_released: false,
            },
        ),
        super::EncodeFailure::Panic,
    );
}

/// Player::KillPlayer replaces this flag on each death, even after a prior resurrection.
pub(super) fn died(ctx: &ReducerContext, player: &crate::WorldEntity) {
    use super::game_native_player;
    let Some(mut owner) = super::world_session(ctx, player.guid) else {
        return;
    };
    let release_timer = !crate::instance::is_instanceable(ctx, player.map_id);
    if owner.release_timer != release_timer {
        owner.release_timer = release_timer;
        ctx.db.game_native_player().connection_id().update(owner);
        super::logout::show_player_field_bytes(ctx, player.guid);
    }
}

pub(super) fn receive(
    ctx: &ReducerContext,
    connection: ConnectionId,
    guid: u64,
    message: ClientOpcodeMessage,
) -> Result<(), Unhandled> {
    let result = match message {
        ClientOpcodeMessage::CMSG_REPOP_REQUEST => {
            super::actor(ctx, guid)?;
            crate::ghost::do_repop(ctx, guid)
        }
        ClientOpcodeMessage::MSG_CORPSE_QUERY => {
            // The client asks once, as it becomes a ghost and before it acknowledges the teleport.
            let viewer = super::available_entity(ctx, guid)?;
            let location = ctx
                .db
                .game_corpse()
                .guid()
                .find(crate::corpse::corpse_guid_for(guid))
                .filter(|corpse| !corpse.is_bones)
                .map(|corpse| {
                    let (map, position) = entrance_marker(ctx, viewer.map_id, corpse.map_id)
                        .unwrap_or((corpse.map_id, [corpse.x, corpse.y, corpse.z]));
                    (map, position, corpse.map_id)
                });
            let response =
                codec::build_corpse_query_response(location).map_err(|error| error.to_string())?;
            return Ok(super::send(
                ctx,
                connection,
                ServerOpcodeMessage::MSG_CORPSE_QUERY(Box::new(response)),
                false,
            )?);
        }
        ClientOpcodeMessage::CMSG_RECLAIM_CORPSE(_) => {
            crate::corpse::apply_reclaim_corpse(ctx, super::actor(ctx, guid)?)
        }
        ClientOpcodeMessage::CMSG_RESURRECT_RESPONSE(request) => {
            if !super::actor(ctx, guid)?.dead {
                return Ok(());
            }
            let Some(offer) = ctx.db.game_resurrect_request().target_guid().find(guid) else {
                return Ok(());
            };
            let accept = request.status != 0;
            if accept && offer.caster_guid != request.guid.guid() {
                return Ok(());
            }
            crate::spell::do_resurrect_response(ctx, guid, accept)
        }
        ClientOpcodeMessage::CMSG_SELF_RES => {
            super::actor(ctx, guid)?;
            crate::spell::do_self_resurrect(ctx, guid)
        }
        ClientOpcodeMessage::CMSG_SPIRIT_HEALER_ACTIVATE(request) => {
            super::actor(ctx, guid)?;
            crate::ghost::spirit_healer_gate(ctx, guid, request.guid.guid())?;
            crate::spell::interrupt_on_npc_interaction(ctx, guid);
            crate::ghost::do_spirit_healer_res(ctx, guid)
        }
        other => return Err(Unhandled::Declined(other)),
    };
    Ok(result?)
}

fn entrance_marker(
    ctx: &ReducerContext,
    viewer_map: u32,
    corpse_map: u32,
) -> Option<(u32, [f32; 3])> {
    if viewer_map == corpse_map {
        return None;
    }
    let dungeon = crate::instance::dungeon_row(ctx, corpse_map)?;
    let map = u32::try_from(dungeon.ghost_entrance_map).ok()?;
    let (x, y) = (dungeon.ghost_entrance_x, dungeon.ghost_entrance_y);
    let z = crate::terrain::ground_z(ctx, map, x, y)?;
    Some((map, [x, y, z]))
}

pub(super) fn confirm_spirit_healer(
    ctx: &ReducerContext,
    connection: ConnectionId,
    guid: u64,
) -> Result<(), String> {
    super::send(
        ctx,
        connection,
        ServerOpcodeMessage::SMSG_SPIRIT_HEALER_CONFIRM(SMSG_SPIRIT_HEALER_CONFIRM {
            guid: lyracore_protocol::messages::Guid::new(guid),
        }),
        false,
    )
}

pub(super) fn create(corpse: &Corpse) -> codec::ObjectCreate {
    codec::build_corpse_create_object(&codec::CorpseView {
        guid: corpse.guid,
        owner_guid: corpse.owner_guid,
        x: corpse.x,
        y: corpse.y,
        z: corpse.z,
        orientation: corpse.orientation,
        display_id: corpse.display_id,
        bytes_1: corpse.bytes_1,
        bytes_2: corpse.bytes_2,
        is_bones: corpse.is_bones,
        insignia: corpse.insignia,
        guild_id: corpse.guild_id,
        hide_helm: corpse.hide_equipment_flags & HIDE_HELM != 0,
        hide_cloak: corpse.hide_equipment_flags & HIDE_CLOAK != 0,
        worn_items: corpse.worn_items.clone().unwrap_or_default(),
    })
}

pub(crate) fn corpse_created(ctx: &ReducerContext, corpse: &Corpse) {
    if let Some((opcode, body)) = reclaim_delay(ctx, corpse) {
        super::send_raw_to_character(ctx, corpse.owner_guid, opcode, body);
    }
}

fn reclaim_delay(ctx: &ReducerContext, corpse: &Corpse) -> Option<(u16, Vec<u8>)> {
    if corpse.is_bones {
        return None;
    }
    let elapsed = reclaim_time(crate::time::now(ctx))
        .saturating_sub(reclaim_time(corpse.created_at))
        .max(0);
    let remaining = corpse.reclaim_delay_micros.saturating_sub(elapsed);
    (remaining > 0).then(|| {
        codec::build_corpse_reclaim_delay_raw(std::time::Duration::from_micros(remaining as u64))
    })
}

pub(crate) fn resurrect_offered(ctx: &ReducerContext, offer: &ResurrectRequest) {
    let (opcode, body) = codec::build_resurrect_request_raw(offer.caster_guid, &offer.caster_name);
    super::send_raw_to_character(ctx, offer.target_guid, opcode, body);
}

pub(super) fn group_event(ctx: &ReducerContext, guid: u64, kind: u8) {
    if kind == lyracore_shared::group::event_kind::DEATH_DURABILITY {
        super::send_to_character(
            ctx,
            guid,
            ServerOpcodeMessage::SMSG_DURABILITY_DAMAGE_DEATH,
            super::EncodeFailure::Disconnect,
        );
    }
}

pub(crate) fn self_resurrection_changed(ctx: &ReducerContext, guid: u64, spell_id: u32) {
    let (opcode, body) = codec::build_self_res_spell_values(guid, spell_id);
    super::send_raw_to_character(ctx, guid, opcode, body);
}

pub(super) fn login_delay(ctx: &ReducerContext, connection: ConnectionId, guid: u64) {
    let Some(player) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(guid)
        .filter(|p| p.dead)
    else {
        return;
    };
    // Player::SendCorpseReclaimDelay(load) skips releases after the death streak expired.
    if let Some((opcode, body)) = ctx
        .db
        .game_corpse()
        .guid()
        .find(crate::corpse::corpse_guid_for(guid))
        .filter(|corpse| reclaim_time(corpse.created_at) <= player.death_expire_micros)
        .and_then(|corpse| reclaim_delay(ctx, &corpse))
    {
        super::send_raw(ctx, connection, opcode, body, false);
    }
}

pub(super) fn replay(ctx: &ReducerContext, guid: u64) {
    if let Some(offer) = ctx.db.game_resurrect_request().target_guid().find(guid) {
        resurrect_offered(ctx, &offer);
    }
    if let Some(option) = ctx
        .db
        .game_self_resurrect_option()
        .character_guid()
        .find(guid)
    {
        self_resurrection_changed(ctx, guid, option.spell_id);
    }
}
