pub(crate) mod route;

use lyracore_protocol::{
    codec::{self, BattlefieldStatus, BattlegroundChat},
    messages::vanilla::{
        opcodes::{ClientOpcodeMessage, ServerOpcodeMessage},
        CMSG_MESSAGECHAT_ChatType,
    },
    world::Packet,
};
use lyracore_shared::battleground::{self as shared, group_join};
use lyracore_shared::constants::{npc_flags, type_mask};
use lyracore_shared::group::RosterPayload;
use spacetimedb::{reducer, table, ConnectionId, ReducerContext, ScheduleAt, Table, Timestamp};

use super::{Rollback, Unhandled};
use crate::battleground::tables::BattlegroundTemplate;
use crate::battleground::{JoinRefusal, JoinSource};
use crate::game_world_entity;

fn raw((opcode, body): (u16, Vec<u8>)) -> Packet {
    Packet { opcode, body }
}

fn system_line(line: &str) -> Packet {
    super::bounded(ServerOpcodeMessage::SMSG_MESSAGECHAT(Box::new(
        codec::build_gm_system_message(line.into()),
    )))
}

fn unavailable() -> Packet {
    system_line("Battlegrounds are not available on this realm.")
}

pub(crate) fn announce(ctx: &ReducerContext, recipient: Option<u64>, message: &str) {
    for line in message.lines() {
        if let Some(guid) = recipient {
            let packet = system_line(line);
            route::reply(ctx, guid, packet.opcode, packet.body);
        } else {
            announce_local(ctx, line);
            route::announce(ctx, line);
        }
    }
}

fn announce_local(ctx: &ReducerContext, line: &str) {
    let packet = system_line(line);
    for guid in super::world_session_characters(ctx) {
        super::send_raw_to_character(ctx, guid, packet.opcode, packet.body.clone());
    }
}

fn empty_slots() -> Vec<Packet> {
    (0..u32::from(shared::QUEUE_SLOTS))
        .map(|slot| raw(codec::build_battlefield_status_none(slot)))
        .collect()
}

fn refused_join() -> Vec<Packet> {
    let mut replies = vec![unavailable()];
    replies.extend(empty_slots());
    replies
}

fn send_all(ctx: &ReducerContext, connection: ConnectionId, packets: Vec<Packet>) {
    for packet in packets {
        super::send_raw(ctx, connection, packet.opcode, packet.body, false);
    }
}

/// What a Shard that runs no battlegrounds answers; see docs/instance-lifecycle.md#battlegrounds.
fn unoffered(message: &ClientOpcodeMessage) -> Option<Vec<Packet>> {
    Some(match message {
        ClientOpcodeMessage::CMSG_BATTLEFIELD_LIST(request) => {
            vec![raw(codec::build_battlefield_list(
                0,
                request.map.as_int(),
                0,
                &[],
            ))]
        }
        ClientOpcodeMessage::CMSG_BATTLEFIELD_STATUS
        | ClientOpcodeMessage::CMSG_LEAVE_BATTLEFIELD(_) => empty_slots(),
        ClientOpcodeMessage::CMSG_BATTLEMASTER_JOIN(_)
        | ClientOpcodeMessage::CMSG_BATTLEFIELD_PORT(_) => refused_join(),
        ClientOpcodeMessage::CMSG_BATTLEMASTER_HELLO(_)
        | ClientOpcodeMessage::CMSG_AREA_SPIRIT_HEALER_QUERY(_)
        | ClientOpcodeMessage::CMSG_AREA_SPIRIT_HEALER_QUEUE(_) => vec![unavailable()],
        ClientOpcodeMessage::MSG_PVP_LOG_DATA => vec![raw(codec::build_pvp_log_data(None, &[]))],
        ClientOpcodeMessage::MSG_BATTLEGROUND_PLAYER_POSITIONS => {
            vec![raw(codec::build_battleground_player_positions(&[], &[]))]
        }
        _ => return None,
    })
}

fn refuse(ctx: &ReducerContext, guid: u64, refusal: JoinRefusal) {
    if refusal.names_deserter() {
        group_joined(ctx, guid, group_join::DESERTERS);
    }
    if let Some(line) = refusal.message() {
        let packet = super::bounded(ServerOpcodeMessage::SMSG_MESSAGECHAT(Box::new(
            codec::build_battleground_chat(
                BattlegroundChat::SystemNeutral,
                0,
                0,
                line.to_owned(),
                0,
            ),
        )));
        route::reply(ctx, guid, packet.opcode, packet.body);
    }
}

fn join(
    ctx: &ReducerContext,
    connection: ConnectionId,
    guid: u64,
    map_id: u32,
    wanted_instance: u32,
    as_group: bool,
    source: JoinSource,
) {
    if crate::battleground::playable_on(ctx, map_id).is_none() {
        send_all(ctx, connection, refused_join());
        return;
    }
    if let Err(refusal) =
        crate::battleground::join(ctx, guid, map_id, wanted_instance, as_group, source)
    {
        refuse(ctx, guid, refusal);
    }
}

/// CMSG_BATTLEFIELD_JOIN, a u32 map: vmangos queues nobody through it on build 5875.
pub(super) fn join_raw(
    ctx: &ReducerContext,
    connection: ConnectionId,
    guid: u64,
    body: &[u8],
) -> Result<(), Rollback> {
    if body.len() != 4 {
        return Err("invalid CMSG_BATTLEFIELD_JOIN body".into());
    }
    super::actor(ctx, guid)?;
    if !crate::battleground::offered(ctx) {
        send_all(ctx, connection, refused_join());
    }
    Ok(())
}

fn battlemaster_service(mask: u32, flags: u32) -> bool {
    mask & type_mask::PLAYER == type_mask::CREATURE && flags & npc_flags::BATTLEMASTER != 0
}

/// A battlemaster's greeting: the list of its battleground, or why the Character may not queue.
pub(super) fn hello(
    ctx: &ReducerContext,
    connection: ConnectionId,
    guid: u64,
    npc_guid: u64,
) -> Result<(), String> {
    let actor = super::actor(ctx, guid)?;
    let Some(npc) = ctx
        .db
        .game_world_entity()
        .guid()
        .find(npc_guid)
        .filter(|npc| {
            crate::helpers::in_same_partition(npc, actor.map_id, actor.instance_id)
                && battlemaster_service(npc.type_mask, npc.npc_flags)
        })
    else {
        return Ok(());
    };
    let Some(map_id) =
        crate::battleground::battlemaster_kind(ctx, npc.entry).and_then(shared::map_of)
    else {
        return Ok(());
    };
    let playable =
        crate::battleground::playable_on(ctx, map_id).filter(|_| crate::battleground::offered(ctx));
    let Some(template) = playable else {
        send_all(ctx, connection, vec![unavailable()]);
        return Ok(());
    };
    let level = crate::helpers::character_by_guid(ctx, guid).map_or(0, |character| character.level);
    if !crate::battleground::level_admits(&template, level) {
        return super::send(
            ctx,
            connection,
            ServerOpcodeMessage::SMSG_NOTIFICATION(Box::new(
                lyracore_protocol::messages::vanilla::SMSG_NOTIFICATION {
                    notification: "You don't meet Battleground level requirements".into(),
                },
            )),
            false,
        );
    }
    crate::spell::interrupt_on_npc_interaction(ctx, guid);
    list(ctx, guid, npc_guid, &template);
    Ok(())
}

fn ignored_battleground_request(message: &ClientOpcodeMessage) -> bool {
    // Invalid maps are ignored. A known map without playable rules still gets the
    // Shard's unavailable response.
    let map = match message {
        ClientOpcodeMessage::CMSG_BATTLEFIELD_LIST(request) => request.map.as_int(),
        ClientOpcodeMessage::CMSG_BATTLEMASTER_JOIN(request) => {
            let map = request.map.as_int();
            if request.join_as_group && shared::kind_of_map(map) == Some(shared::ALTERAC_VALLEY) {
                return true;
            }
            map
        }
        ClientOpcodeMessage::CMSG_BATTLEFIELD_PORT(request) => request.map.as_int(),
        _ => return false,
    };
    shared::kind_of_map(map).is_none()
}

pub(super) fn receive(
    ctx: &ReducerContext,
    connection: ConnectionId,
    guid: u64,
    message: ClientOpcodeMessage,
) -> Result<(), Unhandled> {
    let Some(unoffered) = unoffered(&message) else {
        return Err(Unhandled::Declined(message));
    };
    if !crate::battleground::offered(ctx) {
        send_all(ctx, connection, unoffered);
        return Ok(());
    }
    if ignored_battleground_request(&message) {
        return Ok(());
    }
    match message {
        ClientOpcodeMessage::CMSG_BATTLEMASTER_HELLO(request) => {
            hello(ctx, connection, guid, request.guid.guid())?;
        }
        ClientOpcodeMessage::CMSG_BATTLEFIELD_LIST(request) => {
            super::actor(ctx, guid)?;
            match crate::battleground::playable_on(ctx, request.map.as_int()) {
                Some(template) => list(ctx, guid, guid, &template),
                None => send_all(ctx, connection, unoffered),
            }
        }
        ClientOpcodeMessage::CMSG_BATTLEMASTER_JOIN(request) => {
            super::actor(ctx, guid)?;
            let npc_guid = request.guid.guid();
            let source = if npc_guid == guid {
                JoinSource::Entrance
            } else {
                JoinSource::Battlemaster(npc_guid)
            };
            join(
                ctx,
                connection,
                guid,
                request.map.as_int(),
                request.instance_id,
                request.join_as_group,
                source,
            );
        }
        ClientOpcodeMessage::CMSG_BATTLEFIELD_PORT(request) => {
            super::settled_actor(ctx, guid)?;
            let map_id = request.map.as_int();
            if crate::battleground::playable_on(ctx, map_id).is_none() {
                send_all(ctx, connection, unoffered);
            } else {
                let enters = request.action.as_int() == 1;
                if !route::submit(
                    ctx,
                    guid,
                    route::Action::Port(route::Port {
                        map: map_id,
                        enter: enters,
                    }),
                ) {
                    crate::battleground::answer_invitation(ctx, guid, map_id, enters)?;
                }
            }
        }
        ClientOpcodeMessage::CMSG_LEAVE_BATTLEFIELD(request) => {
            super::actor(ctx, guid)?;
            crate::battleground::request_leave(ctx, guid, request.map.as_int());
        }
        ClientOpcodeMessage::CMSG_BATTLEFIELD_STATUS => {
            let now = crate::time::now(ctx).to_micros_since_unix_epoch();
            ctx.db
                .game_battlefield_status_request()
                .insert(BattlefieldStatusRequest {
                    id: 0,
                    scheduled_at: crate::time::schedule_time(
                        ctx,
                        Timestamp::from_micros_since_unix_epoch(next_session_update(now)),
                    ),
                    connection_id: connection,
                    character_guid: guid,
                });
        }
        ClientOpcodeMessage::MSG_PVP_LOG_DATA => scoreboard(ctx, guid),
        ClientOpcodeMessage::MSG_BATTLEGROUND_PLAYER_POSITIONS => {
            if let Some(carriers) = crate::battleground::positions(ctx, guid) {
                let packet = codec::build_battleground_player_positions(&[], &carriers);
                super::send_raw(ctx, connection, packet.0, packet.1, false);
            }
        }
        ClientOpcodeMessage::CMSG_AREA_SPIRIT_HEALER_QUERY(request) => {
            let guide = request.guid.guid();
            if let Some(wait_ms) = crate::battleground::spirit_guide_time(ctx, guid, guide) {
                let packet = codec::build_area_spirit_healer_time(guide, wait_ms);
                super::send_raw(ctx, connection, packet.0, packet.1, false);
            }
        }
        ClientOpcodeMessage::CMSG_AREA_SPIRIT_HEALER_QUEUE(request) => {
            crate::battleground::queue_for_resurrection(ctx, guid, request.guid.guid());
        }
        other => return Err(Unhandled::Declined(other)),
    }
    Ok(())
}

/// Whether a chat line is battleground chat, and then whether it speaks as the raid's leader.
pub(super) fn chat_kind(chat: &CMSG_MESSAGECHAT_ChatType) -> Option<bool> {
    match chat {
        CMSG_MESSAGECHAT_ChatType::Battleground => Some(false),
        CMSG_MESSAGECHAT_ChatType::BattlegroundLeader => Some(true),
        _ => None,
    }
}

/// `/bg`: the speaker's side hears it; outside a battleground nobody does, as in vmangos.
pub(super) fn team_chat(
    ctx: &ReducerContext,
    guid: u64,
    as_leader: bool,
    language: u32,
    message: &str,
    chat_tag: u8,
) {
    let Some(audience) = crate::battleground::team_chat_audience(ctx, guid, as_leader) else {
        return;
    };
    let kind = if as_leader {
        BattlegroundChat::TeamLeader
    } else {
        BattlegroundChat::Team
    };
    let packet = super::bounded(ServerOpcodeMessage::SMSG_MESSAGECHAT(Box::new(
        codec::build_battleground_chat(kind, guid, language, message.to_owned(), chat_tag),
    )));
    for listener in audience {
        // Both team routes broadcast to the raid, including members who ignore the speaker.
        super::send_raw_to_character(ctx, listener, packet.opcode, packet.body.clone());
    }
}

/// World entry: queue places show again after a login, and a loaded Character takes its place.
pub(super) fn enter(ctx: &ReducerContext, guid: u64, entry: crate::character::WorldEntry) {
    if !crate::battleground::offered(ctx) {
        return;
    }
    if entry == crate::character::WorldEntry::Login
        && !route::submit(ctx, guid, route::Action::Login)
    {
        crate::battleground::session_began(ctx, guid);
    }
    crate::battleground::arrived(ctx, guid);
}

// WorldRunnable targets 50 ms per World::Update. WorldSession handles the
// request on that pass, so measure queue age and invitation time when it runs.
fn next_session_update(now: i64) -> i64 {
    const PERIOD: i64 = 50_000;
    now.saturating_add(PERIOD - now.rem_euclid(PERIOD))
}

#[table(
    accessor = game_battlefield_status_request,
    name = "volatile_game_battlefield_status_request",
    scheduled(answer_battlefield_status),
)]
pub struct BattlefieldStatusRequest {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub scheduled_at: ScheduleAt,
    pub connection_id: ConnectionId,
    pub character_guid: u64,
}

#[reducer]
pub fn answer_battlefield_status(ctx: &ReducerContext, request: BattlefieldStatusRequest) {
    if !crate::time::scheduler_authorized(ctx)
        || !super::world_session(ctx, request.character_guid)
            .is_some_and(|player| player.connection_id == request.connection_id)
    {
        return;
    }
    if route::submit(ctx, request.character_guid, route::Action::Status) {
        return;
    }
    for slot in crate::battleground::statuses(ctx, request.character_guid) {
        status(ctx, request.character_guid, &slot);
    }
}

pub(crate) fn status(ctx: &ReducerContext, guid: u64, slot: &BattlefieldStatus) {
    let (opcode, body) = codec::build_battlefield_status(slot);
    route::reply(ctx, guid, opcode, body);
}

pub(crate) fn status_none(ctx: &ReducerContext, guid: u64, queue_slot: u8) {
    let (opcode, body) = codec::build_battlefield_status_none(u32::from(queue_slot));
    route::reply(ctx, guid, opcode, body);
}

pub(crate) fn group_joined(ctx: &ReducerContext, guid: u64, result: i32) {
    let (opcode, body) = codec::build_group_joined_battleground(result);
    route::reply(ctx, guid, opcode, body);
}

/// SMSG_BATTLEFIELD_LIST; `battlemaster_guid` is the Character's own at an entrance.
pub(crate) fn list(
    ctx: &ReducerContext,
    guid: u64,
    battlemaster_guid: u64,
    template: &BattlegroundTemplate,
) {
    if route::submit(
        ctx,
        guid,
        route::Action::List(route::List {
            map: template.map_id,
            npc: battlemaster_guid,
        }),
    ) {
        return;
    }
    let Some((bracket, instances)) = crate::battleground::listing(ctx, guid, template) else {
        return;
    };
    let (opcode, body) =
        codec::build_battlefield_list(battlemaster_guid, template.map_id, bracket, &instances);
    super::send_raw_to_character(ctx, guid, opcode, body);
}

/// SMSG_AREA_TRIGGER_MESSAGE: u32 length with its terminator, then the text.
pub(crate) fn area_trigger_message(ctx: &ReducerContext, guid: u64, text: &str) {
    let (opcode, body) = codec::build_area_trigger_message(text);
    super::send_raw_to_character(ctx, guid, opcode, body);
}

pub(crate) fn chat(
    ctx: &ReducerContext,
    guid: u64,
    kind: BattlegroundChat,
    source_guid: u64,
    text: &str,
) {
    super::send_to_character(
        ctx,
        guid,
        ServerOpcodeMessage::SMSG_MESSAGECHAT(Box::new(codec::build_battleground_chat(
            kind,
            source_guid,
            0,
            text.to_owned(),
            0,
        ))),
        super::EncodeFailure::Log,
    );
}

pub(crate) fn sound(ctx: &ReducerContext, guid: u64, sound_id: u32) {
    let (opcode, body) = codec::build_play_sound(sound_id);
    super::send_raw_to_character(ctx, guid, opcode, body);
}

pub(crate) fn world_state(ctx: &ReducerContext, guid: u64, state: u32, value: i32) {
    let (opcode, body) = codec::build_update_world_state(state, value);
    super::send_raw_to_character(ctx, guid, opcode, body);
}

pub(crate) fn player_joined(ctx: &ReducerContext, recipient_guid: u64, joined_guid: u64) {
    let (opcode, body) = codec::build_battleground_player_joined(joined_guid);
    super::send_raw_to_character(ctx, recipient_guid, opcode, body);
}

pub(crate) fn player_left(ctx: &ReducerContext, recipient_guid: u64, left_guid: u64) {
    let (opcode, body) = codec::build_battleground_player_left(left_guid);
    super::send_raw_to_character(ctx, recipient_guid, opcode, body);
}

/// SMSG_CLIENT_CONTROL_UPDATE for the Character's own movement; a teleport gives it back.
pub(crate) fn client_control(ctx: &ReducerContext, guid: u64, allow_move: bool) {
    super::motion_permit::refresh_character(ctx, guid);
    let (opcode, body) = codec::build_client_control_update(guid, allow_move);
    super::send_raw_to_character(ctx, guid, opcode, body);
}

pub(crate) fn result(ctx: &ReducerContext, guid: u64, won: bool) {
    let (opcode, body) = codec::build_battlefield_result(won);
    super::send_raw_to_character(ctx, guid, opcode, body);
}

/// MSG_PVP_LOG_DATA for the Character's battleground; nothing outside one.
pub(crate) fn scoreboard(ctx: &ReducerContext, guid: u64) {
    if let Some((winner, scores)) = crate::battleground::scoreboard(ctx, guid) {
        let (opcode, body) = codec::build_pvp_log_data(winner, &scores);
        super::send_raw_to_character(ctx, guid, opcode, body);
    }
}

pub(crate) fn roster(ctx: &ReducerContext, roster: RosterPayload) {
    let state = super::party::RosterState::new(ctx, roster);
    for guid in state.members() {
        if let Some(owner) = super::world_session(ctx, guid) {
            state.send(ctx, owner.connection_id, guid);
            super::visibility::refresh_player_flags(ctx, guid);
        }
    }
}

/// The Character left its Battleground Raid: it sees its own Group again, or none.
pub(crate) fn roster_left(ctx: &ReducerContext, guid: u64) {
    super::visibility::refresh_player_flags(ctx, guid);
    let Some(owner) = super::world_session(ctx, guid) else {
        return;
    };
    if crate::group::group_of(ctx, guid).is_some() {
        super::party::roster(ctx, guid, false);
        return;
    }
    super::member_stats::stop(ctx, owner.connection_id);
    let (opcode, body) = codec::build_group_list_empty();
    super::send_raw(ctx, owner.connection_id, opcode, body, false);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queue_status_uses_the_next_session_update_even_on_a_tick_boundary() {
        let joined = 1_000_000;
        let due = next_session_update(joined + 2_000_000);
        assert_eq!((due - joined) / 1000, 2050);
        assert_eq!(next_session_update(due - 1), due);
        assert_eq!(next_session_update(due - 49_999), due);
    }

    #[test]
    fn list_join_and_port_ignore_non_battleground_maps() {
        use lyracore_protocol::messages::vanilla::{
            CMSG_BATTLEFIELD_LIST, CMSG_BATTLEFIELD_PORT, CMSG_BATTLEMASTER_JOIN,
        };
        for (id, invalid) in [
            (0u32, true),
            (1, true),
            (30, false),
            (489, false),
            (529, false),
        ] {
            let map = id.try_into().unwrap();
            let group =
                ClientOpcodeMessage::CMSG_BATTLEMASTER_JOIN(Box::new(CMSG_BATTLEMASTER_JOIN {
                    map,
                    join_as_group: true,
                    ..Default::default()
                }));
            assert_eq!(ignored_battleground_request(&group), invalid || id == 30);
            for request in [
                ClientOpcodeMessage::CMSG_BATTLEFIELD_LIST(CMSG_BATTLEFIELD_LIST { map }),
                ClientOpcodeMessage::CMSG_BATTLEFIELD_PORT(CMSG_BATTLEFIELD_PORT {
                    map,
                    ..Default::default()
                }),
                ClientOpcodeMessage::CMSG_BATTLEMASTER_JOIN(Box::new(CMSG_BATTLEMASTER_JOIN {
                    map,
                    ..Default::default()
                })),
            ] {
                assert_eq!(ignored_battleground_request(&request), invalid);
            }
        }
        assert!(!ignored_battleground_request(
            &ClientOpcodeMessage::CMSG_BATTLEFIELD_STATUS
        ));
    }

    #[test]
    fn greeting_requires_a_creature_with_battlemaster_service() {
        assert!(battlemaster_service(
            type_mask::CREATURE,
            npc_flags::BATTLEMASTER | npc_flags::GOSSIP
        ));
        assert!(!battlemaster_service(
            type_mask::CREATURE,
            npc_flags::GOSSIP
        ));
        assert!(!battlemaster_service(0, npc_flags::BATTLEMASTER));
        assert!(!battlemaster_service(
            type_mask::PLAYER,
            npc_flags::BATTLEMASTER
        ));
    }
}
