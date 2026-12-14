use lyracore_protocol::{
    codec::{self, *},
    messages::vanilla::opcodes::{ClientOpcodeMessage, ServerOpcodeMessage},
    world::Packet,
};
use spacetimedb::{ConnectionId, ReducerContext};

use super::bounded as message;

/// Returns true if the request was answered or discarded before decoding.
pub(super) fn intercept(
    ctx: &ReducerContext,
    connection_id: ConnectionId,
    opcode: u32,
    body: &[u8],
) -> bool {
    if is_obsolete(opcode) {
        return true;
    }
    let Some(packets) = raw_responses(opcode, body) else {
        return false;
    };
    for packet in packets {
        super::send_raw(ctx, connection_id, packet.opcode, packet.body, false);
    }
    true
}

// Obsolete controls are discarded before readers inspect untrusted sizes, compressed data or enums.
fn is_obsolete(opcode: u32) -> bool {
    matches!(
        opcode,
        CMSG_WORLD_TELEPORT_OPCODE
            | CMSG_DBLOOKUP_OPCODE
            | CMSG_QUERY_OBJECT_POSITION_OPCODE
            | CMSG_QUERY_OBJECT_ROTATION_OPCODE
            | CMSG_ITEM_QUERY_MULTIPLE_OPCODE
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
            | CMSG_TRIGGER_CINEMATIC_CHEAT_OPCODE
            | CMSG_OPENING_CINEMATIC_OPCODE
            | CMSG_GAMEOBJ_CHAIR_USE_OBSOLETE_OPCODE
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
            | CMSG_PLAYER_MACRO_OBSOLETE_OPCODE
            | CMSG_GM_REQUEST_PLAYER_INFO_OPCODE
            | MSG_MOVE_TOGGLE_GRAVITY_CHEAT_OPCODE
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
            | CMSG_GMTICKETSYSTEM_TOGGLE_OPCODE
            | CMSG_GM_UPDATE_TICKET_STATUS_OPCODE
            | CMSG_BOT_DETECTED2_OPCODE
            | CMSG_ENABLE_DAMAGE_LOG_OPCODE
            | CMSG_DEBUG_ACTIONS_START_OPCODE
            | CMSG_DEBUG_ACTIONS_STOP_OPCODE
            | CMSG_LUA_USAGE_OPCODE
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

fn raw_responses(opcode: u32, body: &[u8]) -> Option<Vec<Packet>> {
    match opcode {
        // vmangos drops overlong names before checking permission for `.goname`.
        CMSG_TELEPORT_TO_UNIT_OPCODE => {
            let name = body.split(|byte| *byte == 0).next().unwrap_or_default();
            Some(if name.len() <= 12 {
                vec![message(ServerOpcodeMessage::SMSG_MESSAGECHAT(Box::new(
                    codec::build_gm_system_message(
                        "This command is not available to you.".to_owned(),
                    ),
                )))]
            } else {
                vec![]
            })
        }
        // vmangos skips unhandled packets before decoding their bodies.
        CMSG_SET_LOOKING_FOR_GROUP_OPCODE
        | CMSG_DISABLE_PVP_CHEAT_OPCODE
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
        | CMSG_BUY_LOTTERY_TICKET_OBSOLETE_OPCODE => Some(vec![]),
        _ => None,
    }
}

/// In-world requests the Realm accepts without an answer.
pub(super) fn is_ignored(msg: &ClientOpcodeMessage) -> bool {
    matches!(
        msg,
        ClientOpcodeMessage::MSG_MOVE_TELEPORT_ACK(_)
            | ClientOpcodeMessage::CMSG_MOVE_SPLINE_DONE(_)
            // The far sight view follows PLAYER_FARSIGHT; remote_camera.toml has what is left.
            | ClientOpcodeMessage::CMSG_FAR_SIGHT(_)
            | ClientOpcodeMessage::CMSG_NEXT_CINEMATIC_CAMERA
            | ClientOpcodeMessage::CMSG_CANCEL_GROWTH_AURA
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn obsolete_world_queries_are_discarded() {
        for opcode in [0x0002, 0x0004, 0x0006, 0x0057, CMSG_ZONE_MAP_OPCODE] {
            assert!(is_obsolete(opcode));
        }
    }

    #[test]
    fn obsolete_operator_commands_are_discarded() {
        for opcode in [0x0227, 0x02B2, 0x02B5] {
            assert!(is_obsolete(opcode));
        }
    }

    #[test]
    fn ticket_administration_is_discarded_before_decoding() {
        for opcode in [0x029A, 0x0327] {
            assert!(is_obsolete(opcode));
        }
    }

    #[test]
    fn client_telemetry_is_discarded_before_decoding() {
        for opcode in [0x0017, 0x027D, 0x0315, 0x0316, 0x0323] {
            assert!(is_obsolete(opcode));
        }
    }

    #[test]
    fn looking_for_group_preferences_are_discarded_without_reading_the_body() {
        for body in [&[][..], &[0xff], &[0; 13]] {
            let packets = raw_responses(CMSG_SET_LOOKING_FOR_GROUP_OPCODE, body)
                .expect("the opcode must be intercepted before world decoding");
            assert!(packets.is_empty());
        }
    }
}
