//! Battleground packets of build 5875, as vmangos `Server/Packets/Battleground.cpp` writes them.

use lyracore_shared::battleground::status;

use super::{
    MSG_BATTLEGROUND_PLAYER_POSITIONS_OPCODE, MSG_PVP_LOG_DATA_OPCODE,
    SMSG_BATTLEFIELD_LIST_OPCODE, SMSG_BATTLEFIELD_STATUS_OPCODE,
};
use wow_world_messages::vanilla::{
    Language, PlayerChatTag, SMSG_MESSAGECHAT_ChatType, SMSG_MESSAGECHAT,
};
use wow_world_messages::Guid;

pub const SMSG_GROUP_LIST_OPCODE: u16 = 0x007D;
// vmangos `BattleGround::EndBattleGround` sends these two with an empty body.
pub const SMSG_BATTLEFIELD_WIN_OPCODE: u16 = 0x023F;
pub const SMSG_BATTLEFIELD_LOSE_OPCODE: u16 = 0x0240;
pub const SMSG_UPDATE_WORLD_STATE_OPCODE: u16 = 0x02C3;
pub const SMSG_PLAY_SOUND_OPCODE: u16 = 0x02D2;
pub const SMSG_AREA_SPIRIT_HEALER_TIME_OPCODE: u16 = 0x02E4;
pub const SMSG_GROUP_JOINED_BATTLEGROUND_OPCODE: u16 = 0x02E8;
pub const SMSG_BATTLEGROUND_PLAYER_JOINED_OPCODE: u16 = 0x02EC;
pub const SMSG_BATTLEGROUND_PLAYER_LEFT_OPCODE: u16 = 0x02ED;
pub const SMSG_CLIENT_CONTROL_UPDATE_OPCODE: u16 = 0x0159;

/// The client reads at most this many scoreboard rows.
pub const PVP_LOG_MAX_PLAYERS: usize = 80;

pub fn build_area_trigger_message(text: &str) -> (u16, Vec<u8>) {
    let mut body = (text.len() as u32 + 1).to_le_bytes().to_vec();
    body.extend_from_slice(text.as_bytes());
    body.push(0);
    (0x02B8, body)
}

/// u64 battlemaster, u32 map, u8 bracket, u32 count, then the client instance numbers.
pub fn build_battlefield_list(
    battlemaster_guid: u64,
    map_id: u32,
    bracket: u8,
    instances: &[u32],
) -> (u16, Vec<u8>) {
    let mut body = Vec::with_capacity(17 + instances.len() * 4);
    body.extend_from_slice(&battlemaster_guid.to_le_bytes());
    body.extend_from_slice(&map_id.to_le_bytes());
    body.push(bracket);
    body.extend_from_slice(&(instances.len() as u32).to_le_bytes());
    for instance in instances {
        body.extend_from_slice(&instance.to_le_bytes());
    }
    (SMSG_BATTLEFIELD_LIST_OPCODE, body)
}

/// A queue slot that holds nothing: u32 slot, u32 zero.
pub fn build_battlefield_status_none(queue_slot: u32) -> (u16, Vec<u8>) {
    let mut body = queue_slot.to_le_bytes().to_vec();
    body.extend_from_slice(&0u32.to_le_bytes());
    (SMSG_BATTLEFIELD_STATUS_OPCODE, body)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BattlefieldStatus {
    pub queue_slot: u32,
    pub map_id: u32,
    pub bracket: u8,
    pub client_instance: u32,
    pub status: u32,
    /// ms: the average wait when queued, left to answer when invited, to removal when inside.
    pub time_1: u32,
    /// ms queued, or since the battleground's preparation began.
    pub time_2: u32,
}

/// u32 slot, map, u8 bracket, u32 client instance, status, time; queued and inside add a time.
pub fn build_battlefield_status(view: &BattlefieldStatus) -> (u16, Vec<u8>) {
    if view.status == status::NONE {
        return build_battlefield_status_none(view.queue_slot);
    }
    let mut body = Vec::with_capacity(25);
    body.extend_from_slice(&view.queue_slot.to_le_bytes());
    body.extend_from_slice(&view.map_id.to_le_bytes());
    body.push(view.bracket);
    body.extend_from_slice(&view.client_instance.to_le_bytes());
    body.extend_from_slice(&view.status.to_le_bytes());
    body.extend_from_slice(&view.time_1.to_le_bytes());
    if matches!(view.status, status::WAIT_QUEUE | status::IN_PROGRESS) {
        body.extend_from_slice(&view.time_2.to_le_bytes());
    }
    (SMSG_BATTLEFIELD_STATUS_OPCODE, body)
}

/// A map id for a Group that joined, or a `group_join` result below zero.
pub fn build_group_joined_battleground(result: i32) -> (u16, Vec<u8>) {
    (
        SMSG_GROUP_JOINED_BATTLEGROUND_OPCODE,
        result.to_le_bytes().to_vec(),
    )
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BattlegroundScore {
    pub guid: u64,
    pub rank: u32,
    pub killing_blows: u32,
    pub honorable_kills: u32,
    pub deaths: u32,
    pub bonus_honor: u32,
    /// The battleground's own columns: flag captures and flag returns in Warsong Gulch.
    pub extra: Vec<u32>,
}

/// u8 ended, u8 winner when ended, u32 count; per row u64 guid, five u32 columns, counted extras.
pub fn build_pvp_log_data(winner: Option<u8>, scores: &[BattlegroundScore]) -> (u16, Vec<u8>) {
    let scores = &scores[..scores.len().min(PVP_LOG_MAX_PLAYERS)];
    let mut body = Vec::with_capacity(6 + scores.len() * 40);
    match winner {
        Some(winner) => body.extend_from_slice(&[1, winner]),
        None => body.push(0),
    }
    body.extend_from_slice(&(scores.len() as u32).to_le_bytes());
    for score in scores {
        body.extend_from_slice(&score.guid.to_le_bytes());
        for value in [
            score.rank,
            score.killing_blows,
            score.honorable_kills,
            score.deaths,
            score.bonus_honor,
            score.extra.len() as u32,
        ] {
            body.extend_from_slice(&value.to_le_bytes());
        }
        for value in &score.extra {
            body.extend_from_slice(&value.to_le_bytes());
        }
    }
    (MSG_PVP_LOG_DATA_OPCODE, body)
}

/// u32 count of (u64 guid, f32 x, f32 y) teammates outside the raid, then u8 count of carriers.
pub fn build_battleground_player_positions(
    teammates: &[(u64, f32, f32)],
    carriers: &[(u64, f32, f32)],
) -> (u16, Vec<u8>) {
    let mut body = Vec::with_capacity(5 + (teammates.len() + carriers.len()) * 16);
    let write = |body: &mut Vec<u8>, &(guid, x, y): &(u64, f32, f32)| {
        body.extend_from_slice(&guid.to_le_bytes());
        body.extend_from_slice(&x.to_le_bytes());
        body.extend_from_slice(&y.to_le_bytes());
    };
    body.extend_from_slice(&(teammates.len() as u32).to_le_bytes());
    for teammate in teammates {
        write(&mut body, teammate);
    }
    body.push(carriers.len() as u8);
    for carrier in carriers {
        write(&mut body, carrier);
    }
    (MSG_BATTLEGROUND_PLAYER_POSITIONS_OPCODE, body)
}

/// u64 spirit guide, u32 ms until its next resurrection.
pub fn build_area_spirit_healer_time(guide_guid: u64, next_resurrection_ms: u32) -> (u16, Vec<u8>) {
    let mut body = guide_guid.to_le_bytes().to_vec();
    body.extend_from_slice(&next_resurrection_ms.to_le_bytes());
    (SMSG_AREA_SPIRIT_HEALER_TIME_OPCODE, body)
}

pub fn build_battleground_player_joined(guid: u64) -> (u16, Vec<u8>) {
    (
        SMSG_BATTLEGROUND_PLAYER_JOINED_OPCODE,
        guid.to_le_bytes().to_vec(),
    )
}

pub fn build_battleground_player_left(guid: u64) -> (u16, Vec<u8>) {
    (
        SMSG_BATTLEGROUND_PLAYER_LEFT_OPCODE,
        guid.to_le_bytes().to_vec(),
    )
}

pub fn build_battlefield_result(won: bool) -> (u16, Vec<u8>) {
    let opcode = if won {
        SMSG_BATTLEFIELD_WIN_OPCODE
    } else {
        SMSG_BATTLEFIELD_LOSE_OPCODE
    };
    (opcode, Vec::new())
}

pub fn build_update_world_state(state: u32, value: i32) -> (u16, Vec<u8>) {
    let mut body = state.to_le_bytes().to_vec();
    body.extend_from_slice(&value.to_le_bytes());
    (SMSG_UPDATE_WORLD_STATE_OPCODE, body)
}

pub fn build_play_sound(sound_id: u32) -> (u16, Vec<u8>) {
    (SMSG_PLAY_SOUND_OPCODE, sound_id.to_le_bytes().to_vec())
}

/// vmangos `Player::SetClientControl`: packed mover guid, then u8 1 to move or 0 to stand still.
pub fn build_client_control_update(mover_guid: u64, allow_move: bool) -> (u16, Vec<u8>) {
    let mut body = Vec::with_capacity(10);
    super::values::write_packed_guid_u64(&mut body, mover_guid);
    body.push(u8::from(allow_move));
    (SMSG_CLIENT_CONTROL_UPDATE_OPCODE, body)
}

/// GroupList ends after the leader GUID when the other-member count is zero.
pub fn build_group_list_empty() -> (u16, Vec<u8>) {
    (SMSG_GROUP_LIST_OPCODE, vec![0; 14])
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BattlegroundChat {
    SystemNeutral,
    SystemAlliance,
    SystemHorde,
    Team,
    TeamLeader,
}

/// `sender_guid` names the Character a `$n` in a system text stands for, or the speaker.
pub fn build_battleground_chat(
    kind: BattlegroundChat,
    sender_guid: u64,
    language: u32,
    message: String,
    chat_tag: u8,
) -> SMSG_MESSAGECHAT {
    let sender2 = Guid::new(sender_guid);
    let chat_type = match kind {
        BattlegroundChat::SystemNeutral => SMSG_MESSAGECHAT_ChatType::BgSystemNeutral { sender2 },
        BattlegroundChat::SystemAlliance => SMSG_MESSAGECHAT_ChatType::BgSystemAlliance { sender2 },
        BattlegroundChat::SystemHorde => SMSG_MESSAGECHAT_ChatType::BgSystemHorde { sender2 },
        BattlegroundChat::Team => SMSG_MESSAGECHAT_ChatType::Battleground { sender2 },
        BattlegroundChat::TeamLeader => SMSG_MESSAGECHAT_ChatType::BattlegroundLeader { sender2 },
    };
    SMSG_MESSAGECHAT {
        chat_type,
        language: Language::try_from(language).unwrap_or(Language::Universal),
        message,
        tag: PlayerChatTag::try_from(chat_tag).unwrap_or(PlayerChatTag::None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_team_routes_keep_the_full_addon_language() {
        for kind in [BattlegroundChat::Team, BattlegroundChat::TeamLeader] {
            let chat = build_battleground_chat(kind, 42, u32::MAX, "DBM\t pull ".into(), 0);
            assert_eq!(chat.language, Language::Addon);
            assert_eq!(chat.message, "DBM\t pull ");
        }
    }

    #[test]
    fn the_list_names_the_battlemaster_the_map_the_bracket_and_each_instance() {
        let (opcode, body) = build_battlefield_list(0x0102, 489, 5, &[1, 3]);
        assert_eq!(opcode, 0x023D);
        assert_eq!(
            body,
            [
                0x02, 0x01, 0, 0, 0, 0, 0, 0, 0xE9, 0x01, 0, 0, 5, 2, 0, 0, 0, 1, 0, 0, 0, 3, 0, 0,
                0
            ]
        );
    }

    fn slot(status: u32) -> BattlefieldStatus {
        BattlefieldStatus {
            queue_slot: 1,
            map_id: 489,
            bracket: 2,
            client_instance: 7,
            status,
            time_1: 80_000,
            time_2: 5,
        }
    }

    #[test]
    fn a_control_update_packs_the_mover_and_takes_its_movement() {
        assert_eq!(
            build_client_control_update(0x0000_0000_0000_1205, false),
            (0x0159, vec![0b0000_0011, 0x05, 0x12, 0])
        );
    }

    #[test]
    fn an_empty_slot_is_its_number_and_a_zero() {
        assert_eq!(
            build_battlefield_status(&slot(status::NONE)),
            (0x02D4, vec![1, 0, 0, 0, 0, 0, 0, 0])
        );
    }

    #[test]
    fn only_the_queued_and_inside_states_carry_a_second_time() {
        let head = [
            1, 0, 0, 0, 0xE9, 0x01, 0, 0, 2, 7, 0, 0, 0, 2, 0, 0, 0, 0x80, 0x38, 0x01, 0,
        ];
        for state in [status::WAIT_JOIN, status::WAIT_LEAVE] {
            let mut expected = head;
            expected[13] = state as u8;
            assert_eq!(build_battlefield_status(&slot(state)).1, expected);
        }
        for state in [status::WAIT_QUEUE, status::IN_PROGRESS] {
            let (_, body) = build_battlefield_status(&slot(state));
            assert_eq!(body.len(), 25);
            assert_eq!(body[13], state as u8);
            assert_eq!(body[21..], [5, 0, 0, 0]);
        }
    }

    #[test]
    fn a_running_scoreboard_has_no_winner_byte() {
        let score = BattlegroundScore {
            guid: 9,
            rank: 4,
            killing_blows: 1,
            honorable_kills: 2,
            deaths: 3,
            bonus_honor: 0,
            extra: vec![1, 0],
        };
        let (opcode, running) = build_pvp_log_data(None, std::slice::from_ref(&score));
        assert_eq!(opcode, 0x02E0);
        assert_eq!(running.len(), 1 + 4 + 8 + 6 * 4 + 2 * 4);
        assert_eq!(running[..5], [0, 1, 0, 0, 0]);
        let (_, ended) = build_pvp_log_data(Some(1), &[score]);
        assert_eq!(ended[..6], [1, 1, 1, 0, 0, 0]);
        assert_eq!(ended[6..14], 9u64.to_le_bytes());
        assert_eq!(ended[14..18], [4, 0, 0, 0]);
        assert_eq!(ended[34..38], [2, 0, 0, 0], "two Warsong columns follow");
    }

    #[test]
    fn the_scoreboard_stops_at_the_client_limit() {
        let scores = vec![BattlegroundScore::default(); PVP_LOG_MAX_PLAYERS + 1];
        let (_, body) = build_pvp_log_data(None, &scores);
        assert_eq!(body[1..5], (PVP_LOG_MAX_PLAYERS as u32).to_le_bytes());
    }

    #[test]
    fn positions_list_teammates_then_flag_carriers() {
        let (opcode, body) = build_battleground_player_positions(&[], &[(7, 1.0, 2.0)]);
        assert_eq!(opcode, 0x02E9);
        assert_eq!(body.len(), 4 + 1 + 16);
        assert_eq!(body[..5], [0, 0, 0, 0, 1]);
        assert_eq!(body[5..13], 7u64.to_le_bytes());
        assert_eq!(body[13..17], 1.0f32.to_le_bytes());
        assert_eq!(build_battleground_player_positions(&[], &[]).1, [0; 5]);
    }

    #[test]
    fn small_packets_are_their_fields_in_order() {
        assert_eq!(
            build_group_joined_battleground(-2),
            (0x02E8, vec![0xFE, 0xFF, 0xFF, 0xFF])
        );
        assert_eq!(
            build_area_spirit_healer_time(3, 30_000),
            (0x02E4, vec![3, 0, 0, 0, 0, 0, 0, 0, 0x30, 0x75, 0, 0])
        );
        assert_eq!(
            build_update_world_state(1545, -1),
            (0x02C3, vec![0x09, 0x06, 0, 0, 0xFF, 0xFF, 0xFF, 0xFF])
        );
        assert_eq!(build_play_sound(8232), (0x02D2, vec![0x28, 0x20, 0, 0]));
        assert_eq!(build_battleground_player_joined(5).0, 0x02EC);
        assert_eq!(build_battleground_player_left(5).0, 0x02ED);
        assert_eq!(build_battlefield_result(true), (0x023F, Vec::new()));
        assert_eq!(build_battlefield_result(false), (0x0240, Vec::new()));
        assert_eq!(build_group_list_empty(), (0x007D, vec![0; 14]));
    }
}
