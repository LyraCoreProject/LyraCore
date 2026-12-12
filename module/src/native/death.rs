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
use crate::{game_corpse, Corpse};
use crate::{game_resurrect_request, game_self_resurrect_option, ResurrectRequest};

/// vmangos updates this bit on death and at ghost login. Resurrection leaves it in place.
pub(super) fn set_release_timer(ctx: &ReducerContext, guid: u64, enabled: bool) {
    use super::game_native_player;
    let Some(mut player) = super::world_session(ctx, guid) else {
        return;
    };
    if player.release_timer != enabled {
        player.release_timer = enabled;
        ctx.db.game_native_player().connection_id().update(player);
        super::logout::show_player_field_bytes(ctx, guid);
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
            super::actor(ctx, guid)?;
            let location = ctx
                .db
                .game_corpse()
                .guid()
                .find(crate::corpse::corpse_guid_for(guid))
                .filter(|corpse| !corpse.is_bones)
                .map(|corpse| (corpse.map_id, corpse.x, corpse.y, corpse.z));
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
            super::actor(ctx, guid)?;
            if ctx
                .db
                .game_resurrect_request()
                .target_guid()
                .find(guid)
                .is_none_or(|offer| offer.caster_guid != request.guid.guid())
            {
                return Ok(());
            }
            crate::spell::do_resurrect_response(ctx, guid, request.status != 0)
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
        guild_id: corpse.guild_id,
        hide_helm: corpse.hide_equipment_flags & HIDE_HELM != 0,
        hide_cloak: corpse.hide_equipment_flags & HIDE_CLOAK != 0,
        worn_items: corpse.worn_items.clone().unwrap_or_default(),
    })
}

pub(crate) fn corpse_created(ctx: &ReducerContext, corpse: &Corpse) {
    if corpse.is_bones {
        return;
    }
    let elapsed = crate::time::now(ctx)
        .to_micros_since_unix_epoch()
        .saturating_sub(corpse.created_at.to_micros_since_unix_epoch())
        .max(0);
    let remaining = corpse.reclaim_delay_micros.saturating_sub(elapsed).max(0) as u64;
    let (opcode, body) =
        codec::build_corpse_reclaim_delay_raw(std::time::Duration::from_micros(remaining));
    super::send_raw_to_character(ctx, corpse.owner_guid, opcode, body);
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

pub(super) fn replay(ctx: &ReducerContext, guid: u64) {
    if let Some(corpse) = ctx
        .db
        .game_corpse()
        .guid()
        .find(crate::corpse::corpse_guid_for(guid))
    {
        corpse_created(ctx, &corpse);
    }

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
