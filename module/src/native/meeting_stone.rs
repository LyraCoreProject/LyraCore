use lyracore_protocol::{
    codec,
    messages::vanilla::{
        opcodes::{ClientOpcodeMessage, ServerOpcodeMessage},
        Area,
    },
};
use lyracore_shared::{
    group::GROUP_MAX_MEMBERS,
    meeting_stone::{join_failure_for, queue_status},
};
use spacetimedb::{ConnectionId, ReducerContext};

use super::{Rollback, Unhandled};
use crate::meeting_stone::{self, game_meeting_stone_seeker, SeekerFacts, StoneOpError};

pub(super) fn receive(
    ctx: &ReducerContext,
    connection: ConnectionId,
    guid: u64,
    message: ClientOpcodeMessage,
) -> Result<(), Unhandled> {
    let response = match message {
        ClientOpcodeMessage::CMSG_MEETINGSTONE_JOIN(request) => {
            super::actor(ctx, guid)?;
            let area = meeting_stone::admit(ctx, guid, request.guid.guid())
                .map_err(|refusal| Rollback::silent(refusal.as_tag()))?;
            join_area(ctx, connection, guid, area)?;
            return Ok(());
        }
        ClientOpcodeMessage::CMSG_MEETINGSTONE_LEAVE => {
            super::actor(ctx, guid)?;
            if super::realm_party::submit_stone(
                ctx,
                connection,
                guid,
                super::realm_party::StoneRequest::Leave,
            )? {
                return Ok(());
            }
            meeting_stone::leave(ctx, guid).map_err(|error| match error {
                StoneOpError::Refused(refusal) => Rollback::silent(refusal.as_tag()),
                StoneOpError::Invalid(cause) => Rollback::from(cause),
            })?;
            return Ok(());
        }
        ClientOpcodeMessage::CMSG_MEETINGSTONE_INFO => {
            super::actor(ctx, guid)?;
            if super::realm_party::submit_stone(
                ctx,
                connection,
                guid,
                super::realm_party::StoneRequest::Info,
            )? {
                return Ok(());
            }
            let (area, status) = queue_info(ctx, guid);
            let Some(packet) = codec::build_meetingstone_setqueue(area, status) else {
                spacetimedb::log::warn!("meeting stone seeker {guid} has an unknown area {area}");
                return Ok(());
            };
            ServerOpcodeMessage::SMSG_MEETINGSTONE_SETQUEUE(packet)
        }
        ClientOpcodeMessage::MSG_LOOKING_FOR_GROUP => {
            super::actor(ctx, guid)?;
            ServerOpcodeMessage::MSG_LOOKING_FOR_GROUP(codec::build_looking_for_group())
        }
        other => return Err(Unhandled::Declined(other)),
    };
    Ok(super::send(ctx, connection, response, false)?)
}

// JOIN carries the World-admitted area as u32, not the client's GameObject guid.
pub(super) fn apply_realm(
    ctx: &ReducerContext,
    guid: u64,
    request: super::realm_party::StoneRequest,
) -> Result<(), Rollback> {
    use super::directory::game_character_profile;
    use super::realm_party::game_party_character;
    use super::realm_party::{StonePreference, StoneRequest};
    match request {
        StoneRequest::Join(area) | StoneRequest::JoinWithTree(StonePreference { area, .. }) => {
            let tree = match request {
                StoneRequest::JoinWithTree(preference) if preference.tree <= 2 => {
                    Some(preference.tree)
                }
                _ => None,
            };
            if Area::try_from(area).is_err() {
                return Err("unknown Meeting Stone area".into());
            }
            let mut guids = vec![guid];
            if let Some(member) = crate::group::group_of(ctx, guid) {
                guids.extend(
                    crate::group::members_of(ctx, member.group_id)
                        .iter()
                        .map(|member| member.character_guid),
                );
            }
            guids.sort_unstable();
            guids.dedup();
            let facts: Vec<_> = guids
                .into_iter()
                .filter_map(|guid| {
                    ctx.db
                        .game_party_character()
                        .guid()
                        .find(guid)
                        .map(|character| (character.race, character.class))
                        .or_else(|| {
                            ctx.db
                                .game_character_profile()
                                .guid()
                                .find(guid)
                                .filter(|character| !character.deleted)
                                .map(|character| (character.race, character.class))
                        })
                        .map(|(race, class)| SeekerFacts {
                            character_guid: guid,
                            race,
                            class,
                        })
                })
                .collect();
            meeting_stone::join_with_tree(ctx, guid, area, &facts, tree).map_err(join_error)
        }
        StoneRequest::Leave => meeting_stone::leave(ctx, guid).map_err(|error| match error {
            StoneOpError::Refused(refusal) => Rollback::silent(refusal.as_tag()),
            StoneOpError::Invalid(cause) => Rollback::from(cause),
        }),
        StoneRequest::Info => {
            let (area, status) = queue_info(ctx, guid);
            crate::group::push_event(
                ctx,
                guid,
                lyracore_shared::meeting_stone::event_kind::QUEUE,
                0,
                lyracore_shared::meeting_stone::encode_queue(area, status),
            );
            Ok(())
        }
    }
}

fn join_error(error: StoneOpError) -> Rollback {
    match error {
        StoneOpError::Refused(refusal) => {
            match join_failure_for(refusal).and_then(codec::build_meetingstone_joinfailed) {
                Some(packet) => Rollback::reply(
                    ServerOpcodeMessage::SMSG_MEETINGSTONE_JOINFAILED(packet),
                    refusal.as_tag(),
                ),
                None => Rollback::silent(refusal.as_tag()),
            }
        }
        StoneOpError::Invalid(cause) => Rollback::from(cause),
    }
}

// ScriptCommand_MeetingStone already supplies an area. Only the opcode needs a physical stone.
pub(crate) fn script_join(ctx: &ReducerContext, guid: u64, area: u32) -> bool {
    super::world_session(ctx, guid)
        .is_some_and(|player| join_area(ctx, player.connection_id, guid, area).is_ok())
}

fn join_area(
    ctx: &ReducerContext,
    connection: ConnectionId,
    guid: u64,
    area: u32,
) -> Result<(), Rollback> {
    if Area::try_from(area).is_err() {
        return Ok(());
    }
    if super::realm_party::submit_stone(
        ctx,
        connection,
        guid,
        super::realm_party::StoneRequest::Join(area),
    )? {
        return Ok(());
    }
    let party = crate::group::group_with_members(ctx, guid)
        .map_err(|cause| format!("meeting stone group: {cause:?}"))?;
    let members = match party {
        Some((_, members)) if members.len() <= GROUP_MAX_MEMBERS => members
            .into_iter()
            .map(|member| member.character_guid)
            .collect(),
        _ => vec![guid],
    };
    let facts = members
        .into_iter()
        .filter_map(|guid| {
            crate::helpers::character_by_guid(ctx, guid).map(|character| SeekerFacts {
                character_guid: guid,
                race: character.race,
                class: character.class,
            })
        })
        .collect::<Vec<_>>();
    meeting_stone::join(ctx, guid, area, &facts).map_err(join_error)?;
    Ok(())
}

// A solo INFO requests an offline restore, not a query of the active queue.
// Only a party reports an already active entry (LFGHandler::HandleMeetingStoneInfoOpcode).
fn queue_info(ctx: &ReducerContext, guid: u64) -> (u32, u8) {
    let party_area = ctx
        .db
        .game_meeting_stone_seeker()
        .character_guid()
        .find(guid)
        .filter(|seeker| seeker.group_id != 0)
        .map(|seeker| seeker.area_id);
    info_reply(party_area)
}

fn info_reply(party_area: Option<u32>) -> (u32, u8) {
    party_area.map_or((0, queue_status::NONE), |area| {
        (area, queue_status::JOINED_QUEUE)
    })
}

#[test]
fn only_a_queued_party_reports_an_active_area_on_info() {
    assert_eq!(info_reply(None), (0, 5));
    assert_eq!(info_reply(Some(719)), (719, 1));
}
