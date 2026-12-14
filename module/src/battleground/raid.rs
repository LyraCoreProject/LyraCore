//! BattleGround::AddOrSetPlayerToCorrectBgGroup. A temporary Group owns raid rules,
//! while the seat owns membership so the original Group and its slots survive the port.

use lyracore_shared::group::{GroupKind, RaidSlot};
use spacetimedb::{ReducerContext, Table};

use super::tables::{game_battleground_player, BattlegroundPlayer};
use crate::group::{game_group, Group, GroupMember};

pub(super) fn membership(seat: BattlegroundPlayer) -> GroupMember {
    GroupMember {
        id: seat.entered_micros as u64,
        group_id: seat.raid_id,
        character_guid: seat.character_guid,
        owner_identity: crate::tables::RETIRED_OWNER_IDENTITY,
        raid_slot: seat.raid_slot,
    }
}

pub(crate) fn member(ctx: &ReducerContext, guid: u64) -> Option<GroupMember> {
    super::player(ctx, guid)
        .filter(|p| p.entered && p.raid_id != 0)
        .map(membership)
}

pub(crate) fn members(ctx: &ReducerContext, id: u64) -> Vec<GroupMember> {
    if id == 0 {
        return Vec::new();
    }
    ctx.db
        .game_battleground_player()
        .by_raid()
        .filter(id)
        .map(membership)
        .collect()
}

pub(crate) fn update_slot(ctx: &ReducerContext, member: &GroupMember) -> bool {
    let Some(mut player) = super::player(ctx, member.character_guid)
        .filter(|p| p.raid_id != 0 && p.raid_id == member.group_id)
    else {
        return false;
    };
    player.raid_slot = member.raid_slot;
    ctx.db
        .game_battleground_player()
        .character_guid()
        .update(player);
    true
}

pub(crate) fn send_roster(ctx: &ReducerContext, id: u64) -> bool {
    if id == 0 {
        return false;
    }
    let Some(player) = ctx
        .db
        .game_battleground_player()
        .by_raid()
        .filter(id)
        .next()
    else {
        return false;
    };
    super::battle::send_rosters(ctx, player.instance_id, player.side);
    true
}

pub(super) fn new_raid(leader_guid: u64) -> Group {
    Group {
        group_id: 0,
        leader_guid,
        loot_method: crate::group::loot_method::GROUP,
        loot_threshold: 2,
        rr_cursor: 0,
        master_looter_guid: 0,
        group_type: GroupKind::Raid.wire(),
    }
}

pub(super) fn join(ctx: &ReducerContext, player: &mut BattlegroundPlayer) {
    let groups = ctx.db.game_group();
    let guid = player.character_guid;
    let mut side: Vec<_> = super::battle::entered(ctx, player.instance_id)
        .into_iter()
        .filter(|mate| mate.side == player.side)
        .collect();
    side.sort_unstable_by_key(|mate| (mate.entered_micros, mate.character_guid));
    let taken = side
        .iter()
        .map(|mate| RaidSlot::from_wire_or_default(mate.raid_slot));
    player.raid_slot = RaidSlot::for_raid_joiner(taken).unwrap_or_default().wire();
    let mut group = side
        .iter()
        .find_map(|mate| groups.group_id().find(mate.raid_id))
        .unwrap_or_else(|| {
            groups.insert(new_raid(side.first().map_or(guid, |p| p.character_guid)))
        });
    // An instance already running at the time of the schema addition has unbound seats.
    for mut mate in side.into_iter().filter(|mate| mate.raid_id == 0) {
        mate.raid_id = group.group_id;
        ctx.db
            .game_battleground_player()
            .character_guid()
            .update(mate);
    }
    player.raid_id = group.group_id;
    if group.leader_guid != guid
        && crate::group::group_of(ctx, guid)
            .and_then(|m| groups.group_id().find(m.group_id))
            .is_some_and(|own| own.leader_guid == guid)
    {
        let old = group.leader_guid;
        group.leader_guid = guid;
        groups.group_id().update(group);
        crate::native::visibility::refresh_player_flags(ctx, old);
    }
}

// Group::RemoveMember keeps a battleground raid alive even with a single survivor.
pub(super) fn left(ctx: &ReducerContext, seat: &BattlegroundPlayer) {
    let id = seat.raid_id;
    if id == 0 {
        return;
    }
    let groups = ctx.db.game_group();
    let Some(mut group) = groups.group_id().find(id) else {
        return;
    };
    crate::loot::tag::revoke_group_member(ctx, id, seat.character_guid);
    let mut remaining = members(ctx, id);
    remaining.sort_unstable_by_key(|member| (member.id, member.character_guid));
    let Some(first) = remaining.first() else {
        crate::loot::force_resolve_rolls_for_disband(ctx, &[seat.character_guid], None, Some(id));
        crate::group::clear_target_icons(ctx, id);
        groups.group_id().delete(id);
        return;
    };
    if group.leader_guid == seat.character_guid {
        let leader = crate::group::leader_after_removal_with_presence(
            GroupKind::Raid,
            &remaining,
            seat.character_guid,
            group.leader_guid,
            |guid| crate::group::member_online(ctx, guid),
        )
        .unwrap_or(first.character_guid);
        group.leader_guid = leader;
        groups.group_id().update(group);
        crate::group::announce_leader(ctx, id, leader);
        crate::native::visibility::refresh_player_flags(ctx, leader);
    }
}
