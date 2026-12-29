use lyracore_protocol::{
    codec,
    messages::vanilla::{
        opcodes::{ClientOpcodeMessage, ServerOpcodeMessage},
        MSG_MINIMAP_PING_Client, MSG_RAID_READY_CHECK_Client, MSG_RAID_TARGET_UPDATE_Client,
        MSG_RANDOM_ROLL_Client, PartyOperation, PartyResult, CMSG_GROUP_ASSISTANT_LEADER,
        CMSG_GROUP_CHANGE_SUB_GROUP, CMSG_GROUP_INVITE, CMSG_GROUP_SET_LEADER,
        CMSG_GROUP_SWAP_SUB_GROUP, CMSG_GROUP_UNINVITE, CMSG_GROUP_UNINVITE_GUID, CMSG_LOOT_METHOD,
    },
};
use lyracore_shared::group::{self, event_kind, GroupRefusal, RosterPayload};
use spacetimedb::{log, table, ConnectionId, ReducerContext, SpacetimeType, Table};
use std::collections::BTreeMap;
use std::rc::Rc;

use super::{character::player_name, NativeWorldConnection, Rollback, Unhandled};
use crate::{
    game_world_entity,
    group::{game_group_invite, GroupAction, GroupOpError, Plane},
};

#[derive(SpacetimeType, Default, Clone)]
pub struct BroadcastCooldowns {
    // Retained for stored World Sessions. Party broadcasts have no cooldown.
    ready_until_micros: i64,
    ping_until_micros: i64,
    roll_until_micros: i64,
}

pub(super) enum CommandReply {
    Silent,
    Invite(String),
    Uninvite(String),
    Leave(String),
    Convert,
}

impl CommandReply {
    pub(super) fn packet(&self, result: PartyResult) -> Option<ServerOpcodeMessage> {
        let (operation, member) = match self {
            Self::Silent => return None,
            Self::Invite(_)
                if matches!(result, PartyResult::NotLeader | PartyResult::GroupFull) =>
            {
                (PartyOperation::Invite, String::new())
            }
            Self::Invite(name) => (PartyOperation::Invite, name.clone()),
            Self::Leave(name) => (PartyOperation::Leave, name.clone()),
            Self::Uninvite(name) if result == PartyResult::TargetNotInGroup => {
                (PartyOperation::Leave, name.clone())
            }
            Self::Uninvite(_) if result != PartyResult::Success => {
                (PartyOperation::Leave, String::new())
            }
            Self::Convert if result == PartyResult::Success => {
                (PartyOperation::Invite, String::new())
            }
            Self::Uninvite(_) | Self::Convert => return None,
        };
        Some(ServerOpcodeMessage::SMSG_PARTY_COMMAND_RESULT(Box::new(
            codec::build_party_command_result(operation, member, result),
        )))
    }

    pub(super) fn refused(&self, error: GroupOpError) -> Rollback {
        use GroupRefusal as R;
        let result = match &error {
            GroupOpError::Refused(R::ActionSuppressed) => {
                return Rollback::silent(error.to_string())
            }
            GroupOpError::Refused(R::AlreadyInGroup) => PartyResult::AlreadyInGroup,
            GroupOpError::Refused(R::GroupFull) => PartyResult::GroupFull,
            GroupOpError::Refused(R::NotLeader) => PartyResult::NotLeader,
            GroupOpError::Refused(R::NotInGroup) => PartyResult::NotInGroup,
            GroupOpError::Refused(R::TargetNotInGroup) => PartyResult::TargetNotInGroup,
            GroupOpError::Refused(R::IgnoringYou) => PartyResult::IgnoringYou,
            GroupOpError::Refused(R::WrongFaction) => PartyResult::PlayerWrongFaction,
            GroupOpError::Refused(
                R::ActorUnavailable
                | R::InviteSelf
                | R::NoSuchPlayer
                | R::TargetOffline
                | R::NoPendingInvite
                | R::InviterUnavailable
                | R::KickSelf
                | R::InvalidLootRules
                | R::IntentAlreadyClaimed
                | R::NotRaid
                | R::TargetIsSelf
                | R::InvalidSubgroup
                | R::SubgroupFull
                | R::InvalidTargetIcon,
            )
            | GroupOpError::Invariant(_) => PartyResult::BadPlayerName,
        };
        Rollback::messages(self.packet(result), error.to_string())
    }
}

pub(super) enum PartyRequest<'a> {
    Invite(&'a CMSG_GROUP_INVITE),
    Accept,
    Decline,
    Disband,
    Uninvite(&'a CMSG_GROUP_UNINVITE),
    UninviteGuid(&'a CMSG_GROUP_UNINVITE_GUID),
    LootMethod(&'a CMSG_LOOT_METHOD),
    RaidConvert,
    SetLeader(&'a CMSG_GROUP_SET_LEADER),
    Assistant(&'a CMSG_GROUP_ASSISTANT_LEADER),
    ChangeSubgroup(&'a CMSG_GROUP_CHANGE_SUB_GROUP),
    SwapSubgroup(&'a CMSG_GROUP_SWAP_SUB_GROUP),
    ReadyCheck(&'a MSG_RAID_READY_CHECK_Client),
    TargetUpdate(&'a MSG_RAID_TARGET_UPDATE_Client),
    MinimapPing(&'a MSG_MINIMAP_PING_Client),
    RandomRoll(&'a MSG_RANDOM_ROLL_Client),
}

impl<'a> PartyRequest<'a> {
    pub(super) fn of(message: &'a ClientOpcodeMessage) -> Option<Self> {
        use ClientOpcodeMessage as M;
        Some(match message {
            M::CMSG_GROUP_INVITE(request) => Self::Invite(request),
            M::CMSG_GROUP_ACCEPT => Self::Accept,
            M::CMSG_GROUP_DECLINE => Self::Decline,
            M::CMSG_GROUP_DISBAND => Self::Disband,
            M::CMSG_GROUP_UNINVITE(request) => Self::Uninvite(request),
            M::CMSG_GROUP_UNINVITE_GUID(request) => Self::UninviteGuid(request),
            M::CMSG_LOOT_METHOD(request) => Self::LootMethod(request),
            M::CMSG_GROUP_RAID_CONVERT => Self::RaidConvert,
            M::CMSG_GROUP_SET_LEADER(request) => Self::SetLeader(request),
            M::CMSG_GROUP_ASSISTANT_LEADER(request) => Self::Assistant(request),
            M::CMSG_GROUP_CHANGE_SUB_GROUP(request) => Self::ChangeSubgroup(request),
            M::CMSG_GROUP_SWAP_SUB_GROUP(request) => Self::SwapSubgroup(request),
            M::MSG_RAID_READY_CHECK(request) => Self::ReadyCheck(request),
            M::MSG_RAID_TARGET_UPDATE(request) => Self::TargetUpdate(request),
            M::MSG_MINIMAP_PING(request) => Self::MinimapPing(request),
            M::MSG_RANDOM_ROLL(request) => Self::RandomRoll(request),
            _ => return None,
        })
    }
}

pub(super) fn receive(
    ctx: &ReducerContext,
    connection: &NativeWorldConnection,
    guid: u64,
    message: ClientOpcodeMessage,
) -> Result<(), Unhandled> {
    use GroupAction as A;
    let Some(request) = PartyRequest::of(&message) else {
        return Err(Unhandled::Declined(message));
    };
    let actor = super::available_entity(ctx, guid)?;
    // vmangos refuses these inside a battleground.
    if matches!(
        request,
        PartyRequest::Disband
            | PartyRequest::RaidConvert
            | PartyRequest::Uninvite(_)
            | PartyRequest::UninviteGuid(_)
    ) && crate::battleground::participates(ctx, guid)
    {
        return Ok(refuse_in_battleground(
            ctx,
            connection.connection_id,
            guid,
            request,
        )?);
    }
    if super::realm_party::submit(ctx, connection.connection_id, guid, &message)? {
        return Ok(());
    }
    let Some((action, reply)) = command(ctx, guid, actor.class(), request)? else {
        return Ok(());
    };
    let ignore_refusal = matches!(
        action,
        A::ReadyCheckStart | A::MinimapPing { .. } | A::RandomRoll { .. }
    );
    let send_success = || -> Result<(), String> {
        if let Some(packet) = reply.packet(PartyResult::Success) {
            super::send(ctx, connection.connection_id, packet, false)?;
        }
        Ok(())
    };
    // Conversion sends success before the roster. A refusal rolls back both in this reducer.
    if matches!(action, A::RaidConvert) {
        send_success()?;
    }
    if let Err(error) = apply_command(ctx, Plane::Shard, guid, action) {
        if ignore_refusal && matches!(error, GroupOpError::Refused(_)) {
            return Ok(());
        }
        return Err(reply.refused(error).into());
    }
    if let A::Invite(target) = action {
        crate::group::answer_sessionless_invite(ctx, target)
            .map_err(|error| reply.refused(error))?;
    }
    if !matches!(action, A::RaidConvert) {
        send_success()?;
    }
    Ok(())
}

pub(crate) fn ignores_inviter(
    ctx: &ReducerContext,
    plane: Plane,
    target: u64,
    inviter: u64,
) -> bool {
    match plane {
        Plane::Shard => super::chat::ignores(ctx, target, inviter),
        Plane::RealmShard => super::realm_guild::invitee_by_guid(ctx, inviter, target)
            .is_some_and(|player| player.ignores_actor),
    }
}

pub(super) fn apply_command(
    ctx: &ReducerContext,
    plane: Plane,
    guid: u64,
    action: GroupAction,
) -> Result<(), GroupOpError> {
    // Deliver leave success before the roster clear, including on World Shards where
    // the command answer and the roster report can arrive independently.
    if matches!(action, GroupAction::Leave { .. }) && crate::group::group_of(ctx, guid).is_some() {
        let name = super::realm_party::name(ctx, guid).ok_or(GroupRefusal::ActorUnavailable)?;
        crate::group::push_event(ctx, guid, event_kind::LEAVE_SUCCESS, 0, name);
    }
    crate::group::apply_action(ctx, plane, guid, action)
}

/// vmangos judges uninvite permissions against the Battleground Raid. Leave and convert get no answer.
fn refuse_in_battleground(
    ctx: &ReducerContext,
    connection: ConnectionId,
    guid: u64,
    request: PartyRequest,
) -> Result<(), String> {
    match request {
        PartyRequest::Uninvite(request) => {
            let is_named = |member: u64| {
                super::realm_party::name(ctx, member)
                    .is_some_and(|name| name.eq_ignore_ascii_case(&request.name))
            };
            if is_named(guid) {
                return Ok(());
            }
            let mates = crate::battleground::raid_mates(ctx, guid).unwrap_or_default();
            if !mates.into_iter().any(is_named) {
                let reply = CommandReply::Uninvite(request.name.clone());
                if let Some(packet) = reply.packet(PartyResult::TargetNotInGroup) {
                    super::send(ctx, connection, packet, false)?;
                }
                return Ok(());
            }
        }
        PartyRequest::UninviteGuid(request) if request.guid.guid() != guid => {}
        _ => return Ok(()),
    }
    if crate::group::active_membership(ctx, guid)
        .ok()
        .flatten()
        .is_some_and(|(member, group)| crate::group::manages_raid(&group, &member))
    {
        let (opcode, body) = codec::build_battleground_uninvite_refusal();
        super::send_raw(ctx, connection, opcode, body, false);
    } else if let Some(packet) =
        CommandReply::Uninvite(String::new()).packet(PartyResult::NotLeader)
    {
        super::send(ctx, connection, packet, false)?;
    }
    Ok(())
}

pub(super) fn command(
    ctx: &ReducerContext,
    guid: u64,
    class: u8,
    request: PartyRequest,
) -> Result<Option<(GroupAction, CommandReply)>, Rollback> {
    use GroupAction as A;
    use PartyRequest as P;
    let command = match request {
        P::Invite(request) => {
            let name = player_name(&request.name);
            let reply = CommandReply::Invite(name.clone().unwrap_or_else(|| request.name.clone()));
            let target = name
                .as_deref()
                .and_then(|name| named_character(ctx, name))
                .ok_or_else(|| reply.refused(GroupRefusal::NoSuchPlayer.into()))?;
            (A::Invite(target), reply)
        }
        P::Accept => (A::Accept { class }, CommandReply::Silent),
        P::Decline => (A::Decline, CommandReply::Silent),
        P::Disband => (
            A::Leave {
                cause: group::leave_cause::LEFT,
            },
            CommandReply::Silent,
        ),
        P::Uninvite(request) => {
            let (Some(name), Some(own)) = (
                player_name(&request.name),
                crate::group::group_of(ctx, guid),
            ) else {
                return Ok(None);
            };
            let target = named_member(ctx, guid, &name).or_else(|| {
                named_character(ctx, &name).filter(|target| {
                    ctx.db
                        .game_group_invite()
                        .by_target()
                        .filter(*target)
                        .any(|invite| invite.group_id == own.group_id)
                })
            });
            if target == Some(guid) {
                return Ok(None);
            }
            let reply = CommandReply::Uninvite(name);
            let target =
                target.ok_or_else(|| reply.refused(GroupRefusal::TargetNotInGroup.into()))?;
            (A::Uninvite(target), reply)
        }
        P::UninviteGuid(request) => {
            if request.guid.guid() == guid {
                return Ok(None);
            }
            (
                A::Uninvite(request.guid.guid()),
                CommandReply::Uninvite(String::new()),
            )
        }
        P::LootMethod(request) => (
            A::LootMethod {
                method: request.loot_setting.as_int(),
                master: request.loot_master.guid(),
                threshold: request.loot_threshold.as_int(),
            },
            CommandReply::Silent,
        ),
        P::RaidConvert => (A::RaidConvert, CommandReply::Convert),
        P::SetLeader(request) => (A::SetLeader(request.guid.guid()), CommandReply::Silent),
        P::Assistant(request) => (
            A::SetAssistant {
                target: request.guid.guid(),
                promote: request.set_assistant,
            },
            CommandReply::Silent,
        ),
        P::ChangeSubgroup(request) => {
            let Some(target) = named_member(ctx, guid, &request.name) else {
                return Ok(None);
            };
            (
                A::ChangeSubgroup {
                    target,
                    subgroup: request.group_number,
                },
                CommandReply::Silent,
            )
        }
        P::SwapSubgroup(request) => {
            let Some(first) = named_member(ctx, guid, &request.name) else {
                return Ok(None);
            };
            let Some(second) = named_member(ctx, guid, &request.swap_with_name) else {
                return Ok(None);
            };
            (A::SwapSubgroup { first, second }, CommandReply::Silent)
        }
        P::ReadyCheck(request) => (
            match &request.answer {
                Some(answer) => A::ReadyCheckAnswer(answer.state),
                None => A::ReadyCheckStart,
            },
            CommandReply::Silent,
        ),
        P::TargetUpdate(request) => (target_icon(*request), CommandReply::Silent),
        P::MinimapPing(request) => {
            if !request.position_x.is_finite() || !request.position_y.is_finite() {
                return Ok(None);
            }
            (
                A::MinimapPing {
                    x_bits: u64::from(request.position_x.to_bits()),
                    y_bits: u64::from(request.position_y.to_bits()),
                },
                CommandReply::Silent,
            )
        }
        P::RandomRoll(request) => (
            A::RandomRoll {
                min: u64::from(request.minimum),
                max: u64::from(request.maximum),
            },
            CommandReply::Silent,
        ),
    };
    Ok(Some(command))
}

fn named_character(ctx: &ReducerContext, name: &str) -> Option<u64> {
    crate::helpers::character_by_name(ctx, name)
        .map(|c| c.guid)
        .or_else(|| super::realm_party::named(ctx, name))
}

fn named_member(ctx: &ReducerContext, guid: u64, name: &str) -> Option<u64> {
    let own = crate::group::active_group_of(ctx, guid)?;
    crate::group::members_of(ctx, own.group_id)
        .into_iter()
        .find_map(|member| {
            super::realm_party::name(ctx, member.character_guid)
                .filter(|candidate| candidate.eq_ignore_ascii_case(name))
                .map(|_| member.character_guid)
        })
}

fn target_icon(request: MSG_RAID_TARGET_UPDATE_Client) -> GroupAction {
    use MSG_RAID_TARGET_UPDATE_Client as U;
    let (icon, target) = match request {
        U::RequestIcons => {
            return GroupAction::TargetIcon {
                icon: group::TARGET_ICON_LIST_REQUEST,
                target: 0,
            }
        }
        U::Unknown0 { target } => (0, target),
        U::Unknown1 { target } => (1, target),
        U::Unknown2 { target } => (2, target),
        U::Unknown3 { target } => (3, target),
        U::Unknown4 { target } => (4, target),
        U::Unknown5 { target } => (5, target),
        U::Unknown6 { target } => (6, target),
        U::Unknown7 { target } => (7, target),
        U::Unknown8 { target } => (8, target),
    };
    GroupAction::TargetIcon {
        icon,
        target: target.guid(),
    }
}

/// False in a battleground, where the client shows the side's Battleground Raid instead.
fn shows_own_group(ctx: &ReducerContext, guid: u64) -> bool {
    crate::battleground::raid_of(ctx, guid).is_none()
}

pub(super) struct RosterState {
    roster: RosterPayload,
    // Only local members have a world entry time for their first heartbeat.
    online: BTreeMap<u64, Option<i64>>,
    icons: Vec<group::TargetIcon>,
}

impl PartialEq for RosterState {
    fn eq(&self, other: &Self) -> bool {
        self.roster == other.roster
            && self.icons == other.icons
            && self.online.keys().eq(other.online.keys())
    }
}

impl RosterState {
    pub(super) fn new(ctx: &ReducerContext, roster: RosterPayload) -> Self {
        let online = roster
            .members
            .iter()
            .filter_map(|member| {
                let guid = member.guid;
                let entered = ctx
                    .db
                    .game_world_entity()
                    .guid()
                    .find(guid)
                    .map(|unit| unit.world_entry_micros);
                (entered.is_some() || super::realm_party::online(ctx, guid))
                    .then_some((guid, entered))
            })
            .collect();
        Self {
            roster,
            online,
            icons: Vec::new(),
        }
    }

    pub(super) fn send(&self, ctx: &ReducerContext, connection: ConnectionId, guid: u64) {
        super::member_stats::start(ctx, connection, guid, || {
            self.online
                .get(&guid)
                .copied()
                .flatten()
                .or_else(|| crate::pass::unit(ctx, guid).map(|unit| unit.world_entry_micros))
        });
        let list = codec::build_group_list(guid, &self.roster, |member| {
            self.online.contains_key(&member)
        });
        let (opcode, body) = codec::build_group_list_raw(&list);
        super::send_raw(ctx, connection, opcode, body, false);
        if !self.roster.target_icons.is_empty() {
            let (opcode, body) = codec::build_target_icon_list_raw(&self.roster.target_icons);
            super::send_raw(ctx, connection, opcode, body, false);
        }
    }

    pub(super) fn refresh(
        &self,
        ctx: &ReducerContext,
        group_id: u64,
        guid: u64,
        all_members: bool,
    ) {
        // roster_states already selected this Character's primary Group.
        for member in self.members().filter(|&m| all_members || m == guid) {
            if member != guid
                && !crate::group::primary_roster(group_id, crate::group::memberships(ctx, member))
            {
                continue;
            }
            if let Some(owner) =
                super::recipient(ctx, member).filter(|_| shows_own_group(ctx, member))
            {
                self.send(ctx, owner.connection_id, member);
            }
        }
        if self.roster.kind == group::GroupKind::Raid && shows_own_group(ctx, guid) {
            if let Some(owner) = super::recipient(ctx, guid) {
                let (opcode, body) = codec::build_target_icon_list_raw(&self.icons);
                super::send_raw(ctx, owner.connection_id, opcode, body, false);
            }
        }
    }

    pub(super) fn members(&self) -> impl Iterator<Item = u64> + '_ {
        self.roster.members.iter().map(|m| m.guid)
    }

    pub(super) fn same_members(&self, other: &Self) -> bool {
        self.members().eq(other.members())
    }

    pub(super) fn leads(&self, guid: u64) -> bool {
        self.roster.leader == guid
    }
}

pub(super) fn roster_states(
    ctx: &ReducerContext,
) -> impl FnMut(u64) -> Option<(u64, Rc<RosterState>)> + '_ {
    let mut groups = BTreeMap::new();
    move |guid| {
        let group = crate::group::group_of(ctx, guid)?.group_id;
        let state = groups
            .entry(group)
            .or_insert_with(|| {
                let payload = crate::group::roster_payload(ctx, group)?;
                let mut state = RosterState::new(ctx, RosterPayload::decode(&payload)?);
                if state.roster.kind == group::GroupKind::Raid {
                    state.icons = crate::group::target_icons_of(ctx, group);
                }
                Some(Rc::new(state))
            })
            .clone()?;
        Some((group, state))
    }
}

pub(crate) fn roster_delivery<'a>(
    ctx: &'a ReducerContext,
    payload: &'a str,
) -> impl FnMut(u64) + 'a {
    use crate::battleground::tables::game_battleground_player;
    let battles = ctx.db.game_battleground_player().count() != 0;
    let state = std::cell::LazyCell::new(|| {
        RosterPayload::decode(payload).map(|roster| RosterState::new(ctx, roster))
    });
    move |guid| {
        let Some(owner) = super::recipient(ctx, guid) else {
            return;
        };
        if battles && !shows_own_group(ctx, guid) {
            return;
        }
        if let Some(state) = state.as_ref() {
            state.send(ctx, owner.connection_id, guid);
        }
    }
}

// A transferring client retains its list. Carry a comparison value only.
// The Realm projection remains authoritative for membership on the destination.
#[table(accessor = game_group_transfer_roster)]
pub struct GroupTransferRoster {
    #[primary_key]
    pub character_guid: u64,
    pub payload: Option<String>,
}

crate::outside_table_catalog!(game_group_transfer_roster);
crate::character_owned!(delete, fn sweep_delete_game_group_transfer_roster(ctx, character_guid) {
    ctx.db.game_group_transfer_roster().character_guid().delete(character_guid);
});
crate::character_owned!(transfer, fn sweep_transfer_game_group_transfer_roster(ctx, character_guid, io) {
    crate::transfer::move_rows(
        ctx,
        io,
        || vec![GroupTransferRoster {
            character_guid,
            payload: transfer_roster(ctx, character_guid),
        }],
        |ctx, row: GroupTransferRoster| {
            let rows = ctx.db.game_group_transfer_roster();
            rows.character_guid().delete(row.character_guid);
            rows.insert(row);
        },
    );
});

fn transfer_roster(ctx: &ReducerContext, guid: u64) -> Option<String> {
    let member = crate::group::group_of(ctx, guid)?;
    crate::group::roster_payload(ctx, member.group_id)
}

fn same_roster(before: Option<&str>, after: Option<&str>) -> bool {
    if before == after {
        return true;
    }
    let canonical = |payload: &str| {
        let mut roster = RosterPayload::decode(payload)?;
        // Projection row ids are local. They may order the same members differently.
        roster.members.sort_unstable_by_key(|member| member.guid);
        Some(roster)
    };
    matches!(
        (before.and_then(canonical), after.and_then(canonical)),
        (Some(a), Some(b)) if a == b
    )
}

pub(super) fn enter(ctx: &ReducerContext, guid: u64, entry: crate::character::WorldEntry) {
    let carried = ctx.db.game_group_transfer_roster();
    let previous = carried.character_guid().find(guid);
    if previous.is_some() {
        carried.character_guid().delete(guid);
    }
    if entry == crate::character::WorldEntry::Login {
        // Movement and stats also publish presence. Only login ends a local absence.
        if crate::peer::realm_shard(ctx).is_none() {
            crate::group::leader_presence(ctx, guid, true);
        }
        roster(ctx, guid, true);
    } else if let Some(old) = previous {
        let current = transfer_roster(ctx, guid);
        if !same_roster(old.payload.as_deref(), current.as_deref()) {
            if current.is_some() {
                roster(ctx, guid, false);
            } else {
                group_event(ctx, guid, event_kind::DESTROYED, 0, "");
            }
        }
    }
    super::realm_party::presence(ctx, guid, true);
    if let Some(session) = super::world_session(ctx, guid) {
        // Sending the initial roster starts this timer at login. A World Port
        // keeps the client's roster, but detach stopped the source's timer.
        if entry == crate::character::WorldEntry::WorldPort
            && crate::group::group_of(ctx, guid).is_some()
        {
            super::member_stats::start(ctx, session.connection_id, guid, || {
                crate::pass::unit(ctx, guid).map(|unit| unit.world_entry_micros)
            });
        }
    }
}

pub(crate) fn roster(ctx: &ReducerContext, guid: u64, all_members: bool) {
    if let Some((group, state)) = roster_states(ctx)(guid) {
        state.refresh(ctx, group, guid, all_members);
    }
}

pub(super) fn group_event(ctx: &ReducerContext, guid: u64, kind: u8, other: u64, payload: &str) {
    let Some(owner) = super::recipient(ctx, guid) else {
        return;
    };
    let name = || super::realm_party::name(ctx, other).unwrap_or_default();
    use lyracore_shared::meeting_stone::event_kind as stone_kind;
    use ServerOpcodeMessage as S;
    let packet = match kind {
        event_kind::INVITE => Some(S::SMSG_GROUP_INVITE(Box::new(codec::build_group_invite(
            name(),
        )))),
        event_kind::DECLINE => Some(S::SMSG_GROUP_DECLINE(Box::new(codec::build_group_decline(
            name(),
        )))),
        event_kind::SET_LEADER => Some(S::SMSG_GROUP_SET_LEADER(Box::new(
            codec::build_group_set_leader(name()),
        ))),
        event_kind::LEAVE_SUCCESS => {
            CommandReply::Leave(payload.to_owned()).packet(PartyResult::Success)
        }
        event_kind::ACCEPT_FULL => {
            CommandReply::Invite(String::new()).packet(PartyResult::GroupFull)
        }
        event_kind::UNINVITED | event_kind::DISBANDED if !shows_own_group(ctx, guid) => return,
        event_kind::UNINVITED => Some(S::SMSG_GROUP_UNINVITE),
        event_kind::DISBANDED => Some(S::SMSG_GROUP_DESTROYED),
        event_kind::DESTROYED => {
            if shows_own_group(ctx, guid) {
                super::member_stats::stop(ctx, owner.connection_id);
                let (opcode, body) = codec::build_group_list_empty();
                super::send_raw(ctx, owner.connection_id, opcode, body, false);
            }
            return;
        }
        event_kind::INITIAL_ROSTER | event_kind::LIST => {
            if let Some(roster) =
                RosterPayload::decode(payload).filter(|_| shows_own_group(ctx, guid))
            {
                RosterState::new(ctx, roster).send(ctx, owner.connection_id, guid);
            }
            return;
        }
        event_kind::READY_CHECK => Some(S::MSG_RAID_READY_CHECK(Box::new(
            codec::build_ready_check(),
        ))),
        event_kind::READY_CHECK_ANSWER => group::decode_ready_check_answer(payload).map(|state| {
            S::MSG_RAID_READY_CHECK(Box::new(codec::build_ready_check_answer(other, state)))
        }),
        event_kind::TARGET_ICON_UPDATE => group::TargetIcon::decode(payload)
            .and_then(codec::build_target_icon_update)
            .map(|packet| S::MSG_RAID_TARGET_UPDATE(Box::new(packet))),
        event_kind::TARGET_ICON_LIST => {
            if let Some(icons) = group::decode_target_icons(payload) {
                let (opcode, body) = codec::build_target_icon_list_raw(&icons);
                super::send_raw(ctx, owner.connection_id, opcode, body, false);
            }
            return;
        }
        event_kind::MINIMAP_PING => group::decode_minimap_ping(payload)
            .map(|(x, y)| S::MSG_MINIMAP_PING(Box::new(codec::build_minimap_ping(other, x, y)))),
        event_kind::RANDOM_ROLL => group::decode_random_roll(payload).map(|(min, max, result)| {
            S::MSG_RANDOM_ROLL(Box::new(codec::build_random_roll(other, min, max, result)))
        }),
        stone_kind::QUEUE => lyracore_shared::meeting_stone::decode_queue(payload)
            .and_then(|(area, status)| codec::build_meetingstone_setqueue(area, status))
            .map(S::SMSG_MEETINGSTONE_SETQUEUE),
        stone_kind::MEMBER_ADDED => Some(S::SMSG_MEETINGSTONE_MEMBER_ADDED(
            codec::build_meetingstone_member_added(other),
        )),
        stone_kind::IN_PROGRESS => Some(S::SMSG_MEETINGSTONE_IN_PROGRESS),
        stone_kind::COMPLETE => Some(S::SMSG_MEETINGSTONE_COMPLETE),
        _ => return,
    };
    if let Some(packet) = packet {
        if let Err(cause) = super::send(ctx, owner.connection_id, packet, false) {
            log::warn!("native group event {kind} for {guid}: {cause}");
        }
    } else {
        log::warn!("native group event {kind} for {guid} has an invalid payload");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_transfer_replays_only_a_changed_roster_or_a_disband() {
        let old = Some("7,0,2,0,0|7,Ada,0;9,Bob,0");
        assert!(same_roster(None, None));
        assert!(same_roster(old, Some("7,0,2,0,0|9,Bob,0;7,Ada,0")));
        assert!(!same_roster(old, Some("9,0,2,0,0|7,Ada,0;9,Bob,0")));
        assert!(!same_roster(old, None));
        assert!(!same_roster(None, old));
    }

    #[test]
    fn a_blocked_solo_inviter_gets_no_packet_but_a_competing_inviter_gets_a_refusal() {
        let reply = CommandReply::Invite("Guest".into());
        assert!(matches!(
            reply.refused(GroupRefusal::ActionSuppressed.into()),
            Rollback::Refusal { replies, .. } if replies.is_empty()
        ));
        let expected =
            lyracore_protocol::world::encode(&reply.packet(PartyResult::AlreadyInGroup).unwrap())
                .unwrap();
        assert!(matches!(
            reply.refused(GroupRefusal::AlreadyInGroup.into()),
            Rollback::Refusal { replies, .. } if replies == [expected]
        ));
    }

    #[test]
    fn invite_refusals_name_only_the_player_specific_errors() {
        let reply = CommandReply::Invite("Guest".into());
        for (reason, member, code) in [
            (GroupRefusal::IgnoringYou, "Guest", 8u32),
            (GroupRefusal::WrongFaction, "Guest", 7),
            (GroupRefusal::NotLeader, "", 6),
            (GroupRefusal::GroupFull, "", 3),
        ] {
            let Rollback::Refusal { replies, .. } = reply.refused(reason.into()) else {
                panic!("expected a refusal");
            };
            assert_eq!(replies.len(), 1);
            assert_eq!(replies[0].opcode, 0x007f);
            assert_eq!(
                replies[0].body,
                [
                    0u32.to_le_bytes().as_slice(),
                    member.as_bytes(),
                    &[0],
                    &code.to_le_bytes()
                ]
                .concat()
            );
        }
    }

    #[test]
    fn successful_leave_names_the_leaver_and_uninvite_is_silent() {
        let packet = CommandReply::Leave("Guest".into())
            .packet(PartyResult::Success)
            .unwrap();
        let packet = lyracore_protocol::world::encode(&packet).unwrap();
        assert_eq!(packet.opcode, 0x007f);
        assert_eq!(packet.body, b"\x02\0\0\0Guest\0\0\0\0\0");
        assert!(CommandReply::Uninvite("Guest".into())
            .packet(PartyResult::Success)
            .is_none());
    }
}
