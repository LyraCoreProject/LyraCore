use anyhow::Result;
use lyracore_protocol::{
    codec::{self, *},
    messages::vanilla::opcodes::{ClientOpcodeMessage, ServerOpcodeMessage},
    world::Packet,
};
use spacetimedb::{ConnectionId, ReducerContext};

use super::bounded as message;

/// Ignores an obsolete control or answers an unavailable service from the raw opcode, before any
/// decode. Returns whether it did.
pub(super) fn intercept(
    ctx: &ReducerContext,
    connection_id: ConnectionId,
    opcode: u32,
    body: &[u8],
) -> Result<bool, String> {
    if is_obsolete(opcode) {
        return Ok(true);
    }
    let Some(packets) = raw_responses(opcode, body).map_err(|error| error.to_string())? else {
        return Ok(false);
    };
    for packet in packets {
        super::send_raw(ctx, connection_id, packet.opcode, packet.body, false);
    }
    Ok(true)
}

// Obsolete controls are discarded before readers inspect untrusted sizes, compressed data or enums.
fn is_obsolete(opcode: u32) -> bool {
    matches!(
        opcode,
        CMSG_WORLD_TELEPORT_OPCODE
            | CMSG_ZONE_MAP_OPCODE
            | CMSG_TAXICLEARALLNODES_OPCODE
            | CMSG_TAXIENABLEALLNODES_OPCODE
            | CMSG_TAXISHOWNODES_OPCODE
            | CMSG_TAXICLEARNODE_OPCODE
            | CMSG_TAXIENABLENODE_OPCODE
            | CMSG_PETGODMODE_OPCODE
            | CMSG_UNDRESSPLAYER_OPCODE
            | CMSG_PET_LEVEL_CHEAT_OPCODE
            | CMSG_GAMETIME_SET_OPCODE
            | CMSG_GAMESPEED_SET_OPCODE
            | CMSG_SERVERTIME_OPCODE
            | CMSG_FLAG_QUEST_OPCODE
            | CMSG_FLAG_QUEST_FINISH_OPCODE
            | CMSG_CLEAR_QUEST_OPCODE
            | CMSG_SET_WORLDSTATE_OPCODE
            | CMSG_CLEAR_EXPLORATION_OPCODE
            | CMSG_SET_EXPLORATION_OPCODE
            | CMSG_SET_EXPLORATION_ALL_OPCODE
            | MSG_MOVE_TELEPORT_CHEAT_OPCODE
            | MSG_MOVE_SET_RUN_SPEED_REQUEST_OPCODE
            | MSG_MOVE_SET_RUN_BACK_SPEED_REQUEST_OPCODE
            | MSG_MOVE_SET_WALK_SPEED_REQUEST_OPCODE
            | MSG_MOVE_SET_SWIM_SPEED_REQUEST_OPCODE
            | MSG_MOVE_SET_SWIM_BACK_SPEED_REQUEST_OPCODE
            | MSG_MOVE_SET_TURN_RATE_REQUEST_OPCODE
            | MSG_MOVE_ROOT_REQUEST_OPCODE
            | MSG_MOVE_UNROOT_REQUEST_OPCODE
            | MSG_MOVE_KNOCK_BACK_REQUEST_OPCODE
            | MSG_MOVE_HOVER_REQUEST_OPCODE
            | MSG_MOVE_FEATHER_FALL_REQUEST_OPCODE
            | MSG_MOVE_WATER_WALK_REQUEST_OPCODE
            | MSG_MOVE_TOGGLE_COLLISION_CHEAT_OPCODE
            | CMSG_MOVE_SET_RAW_POSITION_OPCODE
            | CMSG_SHEATHE_OBSOLETE_OPCODE
            | CMSG_GM_REQUEST_PLAYER_INFO_OPCODE
            | MSG_MOVE_TOGGLE_GRAVITY_CHEAT_OPCODE
            | CMSG_MOVE_FALL_RESET_OPCODE
            | CMSG_IGNORE_KNOCKBACK_CHEAT_OPCODE
            | MSG_MOVE_SET_ALL_SPEED_CHEAT_OPCODE
            | MSG_MOVE_SET_RUN_BACK_SPEED_CHEAT_OPCODE
            | MSG_MOVE_SET_RUN_SPEED_CHEAT_OPCODE
            | MSG_MOVE_SET_SWIM_BACK_SPEED_CHEAT_OPCODE
            | MSG_MOVE_SET_SWIM_SPEED_CHEAT_OPCODE
            | MSG_MOVE_SET_TURN_RATE_CHEAT_OPCODE
            | MSG_MOVE_SET_WALK_SPEED_CHEAT_OPCODE
            | MSG_MOVE_TOGGLE_FALL_LOGGING_OPCODE
            | MSG_MOVE_TOGGLE_LOGGING_OPCODE
            | CMSG_MINIGAME_MOVE_OPCODE
            | CMSG_CHAT_FILTERED_OPCODE
            | CMSG_LOTTERY_QUERY_OBSOLETE_OPCODE
            | MSG_NULL_ACTION_OPCODE
            | CMSG_BOOTME_OPCODE
            | CMSG_AUTH_SRP6_BEGIN_OPCODE
            | CMSG_AUTH_SRP6_PROOF_OPCODE
            | CMSG_AUTH_SRP6_RECODE_OPCODE
            | CMSG_SAVE_PLAYER_OPCODE
            | CMSG_GM_SET_SECURITY_GROUP_OPCODE
            | CMSG_GM_NUKE_OPCODE
            | CMSG_RWHOIS_OPCODE
            | CMSG_GM_NUKE_ACCOUNT_OPCODE
            | CMSG_GM_INVIS_OPCODE
            | MSG_GM_BIND_OTHER_OPCODE
            | MSG_GM_SUMMON_OPCODE
            | MSG_GM_SHOWLABEL_OPCODE
            | CMSG_GM_VISION_OPCODE
            | CMSG_GM_SILENCE_OPCODE
            | CMSG_GM_REVEALTO_OPCODE
            | CMSG_GM_FREEZE_OPCODE
            | CMSG_GM_UBERINVIS_OPCODE
            | MSG_GM_ACCOUNT_ONLINE_OPCODE
            | CMSG_LEVEL_CHEAT_OPCODE
            | CMSG_COOLDOWN_CHEAT_OPCODE
            | CMSG_USE_SKILL_CHEAT_OPCODE
            | CMSG_SET_SKILL_CHEAT_OPCODE
            | CMSG_GM_TEACH_OPCODE
            | CMSG_SET_STAT_CHEAT_OPCODE
            | CMSG_XP_CHEAT_OPCODE
            | CMSG_CHARACTER_POINT_CHEAT_OPCODE
            | CMSG_GM_UNTEACH_OPCODE
            | CMSG_GM_RESURRECT_OPCODE
            | CMSG_GM_MOVECORPSE_OPCODE
            | MSG_GM_DESTROY_CORPSE_OPCODE
            | CMSG_GM_DESTROY_ONLINE_CORPSE_OPCODE
            | CMSG_CREATEMONSTER_OPCODE
            | CMSG_DESTROYMONSTER_OPCODE
            | CMSG_CREATEGAMEOBJECT_OPCODE
            | CMSG_MAKEMONSTERATTACKGUID_OPCODE
            | CMSG_FORCEACTION_OPCODE
            | CMSG_FORCEACTIONONOTHER_OPCODE
            | CMSG_FORCEACTIONSHOW_OPCODE
            | CMSG_BEASTMASTER_OPCODE
            | CMSG_GODMODE_OPCODE
            | CMSG_DEBUG_AISTATE_OPCODE
            | CMSG_GM_SUMMONMOB_OPCODE
            | CMSG_PLAYER_AI_CHEAT_OPCODE
            | CMSG_CREATEITEM_OPCODE
            | CMSG_CHEAT_SETMONEY_OPCODE
            | CMSG_GM_CREATE_ITEM_TARGET_OPCODE
            | CMSG_SET_DURABILITY_CHEAT_OPCODE
            | CMSG_SERVER_COMMAND_OPCODE
            | CMSG_SERVER_BROADCAST_OPCODE
            | CMSG_RUN_SCRIPT_OPCODE
            | CMSG_DEBUG_CHANGECELLZONE_OPCODE
            | CMSG_WEATHER_SPEED_CHEAT_OPCODE
            | CMSG_SEND_EVENT_OPCODE
            | CMSG_ADVANCE_SPAWN_TIME_OPCODE
            | CMSG_RECHARGE_OPCODE
            | CMSG_LEARN_SPELL_OPCODE
            | CMSG_NEW_SPELL_SLOT_OPCODE
            | CMSG_UNLEARN_SPELL_OPCODE
            | CMSG_DECHARGE_OPCODE
    )
}

pub(super) fn responses(msg: &ClientOpcodeMessage) -> Option<Vec<Packet>> {
    let response = match msg {
        ClientOpcodeMessage::CMSG_MOUNTSPECIAL_ANIM => unavailable("Mount flourishes"),
        _ => return None,
    };
    Some(vec![response])
}

fn unavailable(service: &str) -> Packet {
    message(ServerOpcodeMessage::SMSG_MESSAGECHAT(Box::new(
        codec::build_gm_system_message(format!("{service} are not available on this realm.")),
    )))
}

fn raw_responses(opcode: u32, body: &[u8]) -> Result<Option<Vec<Packet>>> {
    match opcode {
        CMSG_OPENING_CINEMATIC_OPCODE => {
            anyhow::ensure!(body.is_empty(), "invalid CMSG_OPENING_CINEMATIC body");
            Ok(Some(vec![unavailable("Opening cinematics")]))
        }
        // vmangos runs it as `.goname NAME`, which an ordinary Account may not use, and drops a
        // name longer than MAX_PLAYER_NAME.
        CMSG_TELEPORT_TO_UNIT_OPCODE => {
            let name = body.split(|byte| *byte == 0).next().unwrap_or_default();
            Ok(Some(if name.len() <= 12 {
                vec![message(ServerOpcodeMessage::SMSG_MESSAGECHAT(Box::new(
                    codec::build_gm_system_message(
                        "This command is not available to you.".to_owned(),
                    ),
                )))]
            } else {
                vec![]
            }))
        }
        CMSG_SET_LOOKING_FOR_GROUP_OPCODE => {
            anyhow::ensure!(
                body.len() >= 13
                    && body.last() == Some(&0)
                    && !body[12..body.len() - 1].contains(&0),
                "invalid CMSG_SET_LOOKING_FOR_GROUP body"
            );
            std::str::from_utf8(&body[12..body.len() - 1])?;
            Ok(Some(vec![unavailable("Looking-for-group preferences")]))
        }
        // Unhandled in vmangos and cmangos: ground-item and loot-slot stores, faction cheats,
        // skill-point purchases, lottery, PvP rank, medal and title cheats.
        CMSG_DISABLE_PVP_CHEAT_OPCODE
        | CMSG_SET_PVP_RANK_CHEAT_OPCODE
        | CMSG_ADD_PVP_MEDAL_CHEAT_OPCODE
        | CMSG_DEL_PVP_MEDAL_CHEAT_OPCODE
        | CMSG_SET_PVP_TITLE_OPCODE
        | CMSG_AUTOSTORE_GROUND_ITEM_OPCODE
        | CMSG_STORE_LOOT_IN_SLOT_OPCODE
        | CMSG_SET_FACTION_CHEAT_OPCODE
        | CMSG_RESET_FACTION_CHEAT_OPCODE
        | CMSG_SKILL_BUY_STEP_OPCODE
        | CMSG_SKILL_BUY_RANK_OPCODE
        | CMSG_BUY_LOTTERY_TICKET_OBSOLETE_OPCODE => Ok(Some(vec![])),
        _ => Ok(None),
    }
}

/// In-world requests the Realm accepts without an answer.
pub(super) fn is_ignored(msg: &ClientOpcodeMessage) -> bool {
    matches!(
        msg,
        ClientOpcodeMessage::MSG_MOVE_TELEPORT_ACK(_)
            | ClientOpcodeMessage::CMSG_FORCE_RUN_SPEED_CHANGE_ACK(_)
            | ClientOpcodeMessage::CMSG_FORCE_RUN_BACK_SPEED_CHANGE_ACK(_)
            | ClientOpcodeMessage::CMSG_FORCE_SWIM_SPEED_CHANGE_ACK(_)
            | ClientOpcodeMessage::CMSG_MOVE_HOVER_ACK(_)
            | ClientOpcodeMessage::CMSG_MOVE_FEATHER_FALL_ACK(_)
            | ClientOpcodeMessage::CMSG_FORCE_WALK_SPEED_CHANGE_ACK(_)
            | ClientOpcodeMessage::CMSG_FORCE_SWIM_BACK_SPEED_CHANGE_ACK(_)
            | ClientOpcodeMessage::CMSG_FORCE_TURN_RATE_CHANGE_ACK(_)
            | ClientOpcodeMessage::CMSG_MOVE_SPLINE_DONE(_)
            | ClientOpcodeMessage::CMSG_MOVE_TIME_SKIPPED(_)
            | ClientOpcodeMessage::CMSG_MOVE_NOT_ACTIVE_MOVER(_)
            // The far sight view follows PLAYER_FARSIGHT; remote_camera.toml has what is left.
            | ClientOpcodeMessage::CMSG_FAR_SIGHT(_)
            | ClientOpcodeMessage::CMSG_NEXT_CINEMATIC_CAMERA
            | ClientOpcodeMessage::CMSG_COMPLETE_CINEMATIC
            | ClientOpcodeMessage::CMSG_CANCEL_GROWTH_AURA
    )
}
