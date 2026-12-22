//! The Battleground Queue, as vmangos `BattleGroundQueue` and `RequestBgJoinQueue` at d9173eca.

use std::collections::BTreeSet;

use lyracore_protocol::codec::BattlefieldStatus;
use lyracore_shared::battleground::{self as shared, group_join, status, QueuedGroup, Side};
use lyracore_shared::constants::{npc_flags, type_mask, unit_flags};
use spacetimedb::rand::{rngs::StdRng, seq::SliceRandom, SeedableRng};
use spacetimedb::{reducer, ReducerContext, Table};

use super::tables::{
    ensure_tick, game_battleground, game_battleground_entrance, game_battleground_entry_point,
    game_battleground_queue_group, game_battleground_queue_player, game_battleground_wait,
    Battleground, BattlegroundEntryPoint, BattlegroundQueueGroup, BattlegroundQueuePlayer,
    BattlegroundQueueSettings, BattlegroundTemplate, BattlegroundWait,
};
use super::{battle, elapsed_ms, now_micros};
use crate::native::battleground as notify;
use crate::{game_world_entity, WorldEntity};

/// The bracket byte of a status that names no battleground yet, as vmangos sends its template's.
const NO_BRACKET: u8 = 0xFF;
const ENTRANCE_RANGE: f32 = 50.0;

/// What the Character asked through, which decides where it must stand.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum JoinSource {
    Battlemaster(u64),
    /// The battleground's entrance AreaTrigger; the request names the Character itself.
    Entrance,
    #[cfg_attr(not(feature = "debug_reducers"), allow(dead_code))]
    Unchecked,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum JoinRefusal {
    /// vmangos answers nothing.
    Ignored,
    Deserter,
    GroupDeserter,
    GroupOfflineMember,
    GroupTooLarge,
    GroupMixedFaction,
    GroupMemberQueued,
    GroupNoFreeSlot,
}

impl JoinRefusal {
    /// The line vmangos `SendBattleGroundJoinError` shows the requester.
    pub(crate) fn message(self) -> Option<&'static str> {
        Some(match self {
            Self::Ignored | Self::Deserter => return None,
            Self::GroupDeserter => "Someone in your party is Deserter. You can't join as group.",
            Self::GroupOfflineMember => {
                "Your group has an offline member. Please remove him before joining."
            }
            Self::GroupTooLarge => {
                "Your group is too large for this battleground. Please regroup to join."
            }
            Self::GroupMixedFaction => {
                "Your group has players from the opposing faction. You can't join the battleground as a group."
            }
            Self::GroupMemberQueued => {
                "Someone in your party is already in this battleground queue. (S)he must leave it before joining as group."
            }
            Self::GroupNoFreeSlot => {
                "Someone in your party is already in three battleground queues. You cannot join as group."
            }
        })
    }

    pub(crate) fn names_deserter(self) -> bool {
        matches!(self, Self::Deserter | Self::GroupDeserter)
    }
}

fn rows_of(ctx: &ReducerContext, character_guid: u64) -> Vec<BattlegroundQueuePlayer> {
    ctx.db
        .game_battleground_queue_player()
        .by_character()
        .filter(character_guid)
        .collect()
}

fn row_of(ctx: &ReducerContext, character_guid: u64, kind: u8) -> Option<BattlegroundQueuePlayer> {
    rows_of(ctx, character_guid)
        .into_iter()
        .find(|row| row.kind == kind)
}

fn members(ctx: &ReducerContext, group_id: u64) -> Vec<BattlegroundQueuePlayer> {
    let mut rows: Vec<_> = ctx
        .db
        .game_battleground_queue_player()
        .by_group()
        .filter(group_id)
        .collect();
    rows.sort_unstable_by_key(|row| row.id);
    rows
}

fn member_count(ctx: &ReducerContext, group_id: u64) -> u32 {
    ctx.db
        .game_battleground_queue_player()
        .by_group()
        .filter(group_id)
        .count() as u32
}

fn groups(ctx: &ReducerContext, kind: u8, bracket: u8) -> Vec<BattlegroundQueueGroup> {
    let mut groups: Vec<_> = ctx
        .db
        .game_battleground_queue_group()
        .by_queue()
        .filter((kind, bracket))
        .collect();
    groups.sort_unstable_by_key(|group| {
        (group.normal_since_micros.max(group.joined_micros), group.id)
    });
    groups
}

/// The Characters of each side that hold an invitation to the battleground Instance.
pub(super) fn invited(ctx: &ReducerContext, battleground: &Battleground) -> [u32; 2] {
    let mut counts = [0u32; 2];
    for group in ctx
        .db
        .game_battleground_queue_group()
        .by_invitation()
        .filter(battleground.instance_id)
    {
        counts[usize::from(group.side.min(1))] += member_count(ctx, group.id);
    }
    counts
}

/// The first queue slot the Character does not use, in a queue or in a battleground.
fn free_slot(ctx: &ReducerContext, character_guid: u64) -> Option<u8> {
    let mut used: Vec<u8> = rows_of(ctx, character_guid)
        .iter()
        .map(|row| row.queue_slot)
        .collect();
    used.extend(super::player(ctx, character_guid).map(|player| player.queue_slot));
    (0..shared::QUEUE_SLOTS).find(|slot| !used.contains(slot))
}

pub(crate) fn deserter(ctx: &ReducerContext, character_guid: u64) -> bool {
    crate::spell::has_aura(ctx, character_guid, shared::DESERTER_SPELL)
}

fn wait_key(kind: u8, bracket: u8, side: u8) -> u32 {
    u32::from(kind) << 16 | u32::from(bracket) << 8 | u32::from(side)
}

fn average_wait_ms(ctx: &ReducerContext, group: &BattlegroundQueueGroup) -> u32 {
    ctx.db
        .game_battleground_wait()
        .key()
        .find(wait_key(group.kind, group.bracket, group.side))
        .map_or(0, |wait| shared::average_wait_ms(&wait.samples))
}

fn record_wait(ctx: &ReducerContext, group: &BattlegroundQueueGroup, now: i64) {
    let waits = ctx.db.game_battleground_wait();
    let key = wait_key(group.kind, group.bracket, group.side);
    let stored = waits.key().find(key);
    let known = stored.is_some();
    let mut wait = stored.unwrap_or(BattlegroundWait {
        key,
        samples: Vec::new(),
        next: 0,
    });
    shared::record_wait(
        &mut wait.samples,
        &mut wait.next,
        elapsed_ms(group.joined_micros, now),
    );
    if known {
        waits.key().update(wait);
    } else {
        waits.insert(wait);
    }
}

fn queued_status(
    ctx: &ReducerContext,
    row: &BattlegroundQueuePlayer,
    group: &BattlegroundQueueGroup,
    map_id: u32,
    now: i64,
) -> BattlefieldStatus {
    let invited_to = battleground_of(ctx, group).filter(|_| now < group.invite_expires_micros);
    match invited_to {
        Some(battleground) => BattlefieldStatus {
            queue_slot: u32::from(row.queue_slot),
            map_id,
            bracket: battleground.bracket,
            client_instance: battleground.client_instance,
            status: status::WAIT_JOIN,
            time_1: elapsed_ms(now, group.invite_expires_micros),
            time_2: 0,
        },
        None => waiting_status(ctx, row, group, map_id, now),
    }
}

fn waiting_status(
    ctx: &ReducerContext,
    row: &BattlegroundQueuePlayer,
    group: &BattlegroundQueueGroup,
    map_id: u32,
    now: i64,
) -> BattlefieldStatus {
    BattlefieldStatus {
        queue_slot: u32::from(row.queue_slot),
        map_id,
        bracket: NO_BRACKET,
        client_instance: 0,
        status: status::WAIT_QUEUE,
        time_1: average_wait_ms(ctx, group),
        time_2: elapsed_ms(group.joined_micros, now),
    }
}

/// CMSG_BATTLEFIELD_STATUS: every queue slot the Character uses, in slot order.
pub(crate) fn statuses(ctx: &ReducerContext, character_guid: u64) -> Vec<BattlefieldStatus> {
    let now = now_micros(ctx);
    let mut slots: Vec<BattlefieldStatus> = rows_of(ctx, character_guid)
        .iter()
        .filter_map(|row| {
            let group = ctx
                .db
                .game_battleground_queue_group()
                .id()
                .find(row.group_id)?;
            let map_id = shared::map_of(row.kind)?;
            Some(queued_status(ctx, row, &group, map_id, now))
        })
        .collect();
    if let Some((battleground, player)) = super::participation(ctx, character_guid) {
        slots.push(battle::inside_status(&battleground, &player, now));
    }
    slots.sort_unstable_by_key(|slot| slot.queue_slot);
    slots
}

/// A Character that queues inside a dungeon returns to that dungeon's graveyard outside.
fn return_point(ctx: &ReducerContext, at: &WorldEntity) -> (u32, [f32; 4]) {
    let stands = crate::world::position(ctx, at);
    if crate::instance::is_dungeon_map(at.map_id) {
        let outside =
            crate::graveyard::resolve_graveyard(ctx, at.map_id, stands.x, stands.y, at.race());
        return (outside.map, [outside.x, outside.y, outside.z, outside.o]);
    }
    (at.map_id, stands.pose())
}

/// Both an accepted entrance trigger and a successful queue join set the Character's
/// entry point. Already occupied queue slots keep their own return coordinates.
fn remember_entry_point(
    ctx: &ReducerContext,
    character_guid: u64,
    (map_id, [x, y, z, orientation]): (u32, [f32; 4]),
) {
    let points = ctx.db.game_battleground_entry_point();
    let point = BattlegroundEntryPoint {
        character_guid,
        map_id,
        x,
        y,
        z,
        orientation,
    };
    if points.character_guid().find(character_guid).is_some() {
        points.character_guid().update(point);
    } else {
        points.insert(point);
    }
}

impl BattlegroundEntryPoint {
    /// WorldSession::RequestBgJoinQueue checks the saved point even when the request
    /// names a different battleground from the entrance that opened the list.
    fn entrance_exit(
        &self,
        map: u32,
        (x, y, z): (f32, f32, f32),
        radius: f32,
    ) -> Option<(u32, [f32; 4])> {
        let (dx, dy, dz) = (self.x - x, self.y - y, self.z - z);
        let limit = ENTRANCE_RANGE + radius;
        (self.map_id == map && dx * dx + dy * dy + dz * dz < limit * limit)
            .then_some((self.map_id, [self.x, self.y, self.z, self.orientation]))
    }
}

/// RequestBgJoinQueue checks the battlemaster service, even when the requested map
/// differs from the one the NPC offers in its greeting.
fn at_battlemaster(ctx: &ReducerContext, actor: &WorldEntity, npc_guid: u64) -> bool {
    if crate::taxi::is_in_flight(ctx, actor.guid)
        || crate::spell::cannot_react(ctx, actor.guid)
        || crate::spell::charm::possessor_of(ctx, actor.guid).is_some()
    {
        return false;
    }
    let Some(npc) = ctx.db.game_world_entity().guid().find(npc_guid) else {
        return false;
    };
    if npc.is_player()
        || npc.type_mask & type_mask::CREATURE != type_mask::CREATURE
        || npc.npc_flags & npc_flags::BATTLEMASTER == 0
        || npc.dead
        || npc.health == 0
        || npc.in_combat()
        || npc.unit_flags & unit_flags::NOT_SELECTABLE != 0
        || !crate::helpers::in_same_partition(&npc, actor.map_id, actor.instance_id)
        || crate::spell::charm::is_charmed(ctx, npc.guid)
        || crate::reputation::npc_refuses_service(ctx, &npc, actor)
    {
        return false;
    }
    let visible = if actor.dead || actor.health == 0 {
        crate::npc_interaction::visible_to_dead(ctx, &npc)
    } else {
        !crate::npc_interaction::invisible_to_living(ctx, &npc)
    };
    visible
        && within_battlemaster_range(
            crate::world::distance_sq(ctx, actor, &npc),
            crate::combat::reach::bounding_radius(ctx, actor),
            crate::combat::reach::bounding_radius(ctx, &npc),
        )
}

/// WorldObject::IsWithinDistInMap uses the two bounding radii and INTERACTION_DISTANCE.
fn within_battlemaster_range(distance_sq: f32, player_radius: f32, npc_radius: f32) -> bool {
    let limit = 5.0 + (player_radius + npc_radius);
    distance_sq < limit * limit
}

fn seat(
    ctx: &ReducerContext,
    character_guid: u64,
    group: &BattlegroundQueueGroup,
    queue_slot: u8,
    returns_to: (u32, [f32; 4]),
) -> BattlegroundQueuePlayer {
    // Player::SetBattleGroundEntryPoint keeps the original exit while playing.
    let returns_to = if let Some(player) = super::player(ctx, character_guid) {
        (
            player.return_map,
            [
                player.return_x,
                player.return_y,
                player.return_z,
                player.return_o,
            ],
        )
    } else {
        if crate::native::has_world_session(ctx, character_guid)
            || crate::peer::realm_shard(ctx).is_none()
        {
            remember_entry_point(ctx, character_guid, returns_to);
        }
        returns_to
    };
    let (return_map, [return_x, return_y, return_z, return_o]) = returns_to;
    ctx.db
        .game_battleground_queue_player()
        .insert(BattlegroundQueuePlayer {
            id: 0,
            character_guid,
            group_id: group.id,
            kind: group.kind,
            queue_slot,
            return_map,
            return_x,
            return_y,
            return_z,
            return_o,
            offline_since_micros: 0,
            reminded: false,
            admitted_from: None,
            admitted_connection: 0,
            admitted_until_micros: 0,
        })
}

#[derive(spacetimedb::SpacetimeType, Clone, Copy)]
pub(crate) struct Applicant {
    pub guid: u64,
    pub race: u8,
    pub level: u8,
    pub deserter: bool,
}

fn local_applicant(ctx: &ReducerContext, guid: u64) -> Option<Applicant> {
    let character = crate::helpers::character_by_guid(ctx, guid)?;
    ctx.db.game_world_entity().guid().find(guid)?;
    Some(Applicant {
        guid,
        race: character.race,
        level: character.level,
        deserter: deserter(ctx, guid),
    })
}

/// Checks in the order of vmangos `Group::CanJoinBattleGroundQueue`.
fn member_refusal(
    ctx: &ReducerContext,
    member: Option<Applicant>,
    side: Side,
    kind: u8,
) -> Option<JoinRefusal> {
    let Some(member) = member else {
        return Some(JoinRefusal::GroupOfflineMember);
    };
    let member_guid = member.guid;
    if Side::of_race(member.race) != side {
        return Some(JoinRefusal::GroupMixedFaction);
    }
    if row_of(ctx, member_guid, kind).is_some()
        || super::participation(ctx, member_guid).is_some_and(|(battle, _)| battle.kind == kind)
    {
        return Some(JoinRefusal::GroupMemberQueued);
    }
    if member.deserter {
        return Some(JoinRefusal::GroupDeserter);
    }
    if free_slot(ctx, member_guid).is_none() {
        return Some(JoinRefusal::GroupNoFreeSlot);
    }
    None
}

pub(super) fn join(
    ctx: &ReducerContext,
    character_guid: u64,
    map_id: u32,
    wanted_instance: u32,
    as_group: bool,
    source: JoinSource,
) -> Result<(), JoinRefusal> {
    let template = super::playable_on(ctx, map_id).ok_or(JoinRefusal::Ignored)?;
    let actor = ctx
        .db
        .game_world_entity()
        .guid()
        .find(character_guid)
        .ok_or(JoinRefusal::Ignored)?;
    let applicant = local_applicant(ctx, character_guid).ok_or(JoinRefusal::Ignored)?;
    let returns_to = match source {
        JoinSource::Battlemaster(npc_guid) => {
            if !at_battlemaster(ctx, &actor, npc_guid) {
                return Err(JoinRefusal::Ignored);
            }
            return_point(ctx, &actor)
        }
        JoinSource::Entrance => ctx
            .db
            .game_battleground_entry_point()
            .character_guid()
            .find(character_guid)
            .and_then(|point| {
                point.entrance_exit(
                    actor.map_id,
                    crate::world::position(ctx, &actor).point(),
                    crate::combat::reach::bounding_radius(ctx, &actor),
                )
            })
            .ok_or(JoinRefusal::Ignored)?,
        JoinSource::Unchecked => return_point(ctx, &actor),
    };
    if super::participates(ctx, character_guid) {
        return Err(JoinRefusal::Ignored);
    }
    if notify::route::join(
        ctx,
        character_guid,
        map_id,
        wanted_instance,
        as_group,
        returns_to,
    ) {
        return Ok(());
    }
    let roster = if as_group {
        let own = crate::group::group_of(ctx, character_guid).ok_or(JoinRefusal::Ignored)?;
        Some(
            crate::group::members_of(ctx, own.group_id)
                .into_iter()
                .map(|member| local_applicant(ctx, member.character_guid))
                .collect(),
        )
    } else {
        None
    };
    enqueue(
        ctx,
        applicant,
        &template,
        wanted_instance,
        roster,
        returns_to,
    )
}

pub(crate) fn enqueue(
    ctx: &ReducerContext,
    applicant: Applicant,
    template: &BattlegroundTemplate,
    wanted_instance: u32,
    roster: Option<Vec<Option<Applicant>>>,
    returns_to: (u32, [f32; 4]),
) -> Result<(), JoinRefusal> {
    let character_guid = applicant.guid;
    if notify::route::host(ctx) != Some(ctx.database_identity())
        || super::participates(ctx, character_guid)
    {
        return Err(JoinRefusal::Ignored);
    }
    let map_id = template.map_id;
    let side = Side::of_race(applicant.race);
    let as_group = roster.is_some();
    let bracket =
        shared::bracket_of(template.min_level, applicant.level).ok_or(JoinRefusal::Ignored)?;
    let now = now_micros(ctx);
    let mut entry = BattlegroundQueueGroup {
        id: 0,
        kind: template.kind,
        bracket,
        side: side.index(),
        joined_micros: now,
        wanted_instance,
        invited_instance: 0,
        invite_expires_micros: 0,
        premade: false,
        normal_since_micros: 0,
    };
    let seated: Vec<(BattlegroundQueuePlayer, BattlegroundQueueGroup)> =
        if let Some(roster) = roster {
            if roster.len() as u32 > template.max_players_per_team {
                return Err(JoinRefusal::GroupTooLarge);
            }
            // vmangos checks every member before it seats or answers any of them.
            let refusal = roster
                .iter()
                .find_map(|member| member_refusal(ctx, *member, side, template.kind));
            if let Some(refusal) = refusal {
                return Err(refusal);
            }
            entry.premade = premade_wait(ctx) != 0 && roster.len() as u32 >= premade_size(ctx);
            let entry = ctx.db.game_battleground_queue_group().insert(entry);
            let mut seated = Vec::new();
            for member in roster.into_iter().flatten() {
                let guid = member.guid;
                let fits = shared::bracket_of(template.min_level, member.level) == Some(bracket);
                match free_slot(ctx, guid).filter(|_| fits) {
                    Some(slot) => {
                        seated.push((seat(ctx, guid, &entry, slot, returns_to), entry.clone()))
                    }
                    None => notify::group_joined(ctx, guid, group_join::FAILED),
                }
            }
            if seated.is_empty() {
                ctx.db.game_battleground_queue_group().id().delete(entry.id);
                return Err(JoinRefusal::Ignored);
            }
            seated
        } else {
            if applicant.deserter {
                return Err(JoinRefusal::Deserter);
            }
            if row_of(ctx, character_guid, template.kind).is_some() {
                return Err(JoinRefusal::Ignored);
            }
            let slot = free_slot(ctx, character_guid).ok_or(JoinRefusal::Ignored)?;
            let entry = ctx.db.game_battleground_queue_group().insert(entry);
            vec![(seat(ctx, character_guid, &entry, slot, returns_to), entry)]
        };
    let mode = setting(ctx, "Battleground.QueueAnnouncer.Join", 0).min(2);
    if mode != 0 && !seated[0].1.premade {
        let counts = waiting(ctx, template.kind, bracket)
            .normal
            .map(|side| side.iter().map(|group| group.size).sum());
        let levels = shared::bracket_levels(template.min_level, template.max_level, bracket);
        let line = queue_announcement(
            mode == 2,
            shared::name_of(template.kind),
            levels,
            counts,
            template.min_players_per_team,
        );
        notify::announce(ctx, (mode == 1).then_some(character_guid), &line);
    }
    // vmangos answers a join that names a running battleground with its bracket and number.
    let named = ctx
        .db
        .game_battleground()
        .by_kind()
        .filter(template.kind)
        .find(|running| {
            wanted_instance != 0
                && running.bracket == bracket
                && running.client_instance == wanted_instance
        });
    for (row, entry) in &seated {
        let mut slot = queued_status(ctx, row, entry, map_id, now);
        // The queue answers a join before any time in the queue has passed.
        slot.time_2 = 0;
        if let Some(named) = &named {
            slot.bracket = named.bracket;
            slot.client_instance = named.client_instance;
        }
        notify::status(ctx, row.character_guid, &slot);
        if as_group {
            notify::group_joined(ctx, row.character_guid, map_id as i32);
        }
    }
    ensure_tick(ctx);
    update(ctx, template, bracket);
    Ok(())
}

/// vmangos `HandleAreaTriggerOpcode` for `areatrigger_bg_entrance`. Returns whether it is one.
pub(super) fn entrance_entered(ctx: &ReducerContext, character_guid: u64, trigger_id: u32) -> bool {
    let Some(entrance) = ctx
        .db
        .game_battleground_entrance()
        .trigger_id()
        .find(trigger_id)
    else {
        return false;
    };
    let Some(template) = shared::map_of(entrance.kind).and_then(|map| super::playable_on(ctx, map))
    else {
        return true;
    };
    let Some(character) = crate::helpers::character_by_guid(ctx, character_guid) else {
        return true;
    };
    if !super::level_admits(&template, character.level)
        || Side::of_race(character.race).faction() != entrance.team
    {
        // vmangos names the side the Character is not on, whichever check refused.
        let side = match Side::of_race(character.race) {
            Side::Alliance => "Horde",
            Side::Horde => "Alliance",
        };
        let level = template.min_level;
        let ordinal = if level % 2 == 1 { "st" } else { "th" };
        notify::area_trigger_message(
            ctx,
            character_guid,
            &format!("You must be in the {side} and at least {level}{ordinal} level to enter."),
        );
        return true;
    }
    remember_entry_point(
        ctx,
        character_guid,
        (
            entrance.exit_map,
            [
                entrance.exit_x,
                entrance.exit_y,
                entrance.exit_z,
                entrance.exit_o,
            ],
        ),
    );
    notify::list(ctx, character_guid, character_guid, &template);
    true
}

fn battleground_of(ctx: &ReducerContext, group: &BattlegroundQueueGroup) -> Option<Battleground> {
    if group.invited_instance == 0 {
        return None;
    }
    ctx.db
        .game_battleground()
        .instance_id()
        .find(group.invited_instance)
}

/// Takes the Character's row out of its queue entry, and the entry with its last row.
fn unseat(ctx: &ReducerContext, row: &BattlegroundQueuePlayer) {
    ctx.db.game_battleground_queue_player().id().delete(row.id);
    if row.offline_since_micros != 0 && rows_of(ctx, row.character_guid).is_empty() {
        ctx.db
            .game_battleground_entry_point()
            .character_guid()
            .delete(row.character_guid);
    }
    if ctx
        .db
        .game_battleground_queue_player()
        .by_group()
        .filter(row.group_id)
        .next()
        .is_none()
    {
        ctx.db
            .game_battleground_queue_group()
            .id()
            .delete(row.group_id);
    }
}

/// CMSG_BATTLEFIELD_PORT with action 0, and every other way out of one queue.
pub(crate) fn leave(ctx: &ReducerContext, character_guid: u64, kind: u8, tell: bool) {
    let Some(row) = row_of(ctx, character_guid, kind) else {
        return;
    };
    let group = ctx
        .db
        .game_battleground_queue_group()
        .id()
        .find(row.group_id);
    unseat(ctx, &row);
    if tell {
        notify::status_none(ctx, character_guid, row.queue_slot);
    }
    if let (Some(group), Some(template)) = (group, super::template(ctx, kind)) {
        update(ctx, &template, group.bracket);
    }
}

/// Temporarily remove seats without releasing the group during a Transfer sweep.
pub(crate) fn detach_for_transfer(ctx: &ReducerContext, guid: u64) -> Vec<BattlegroundQueuePlayer> {
    let seats = rows_of(ctx, guid);
    for seat in &seats {
        ctx.db.game_battleground_queue_player().id().delete(seat.id);
    }
    seats
}

pub(crate) fn restore_after_transfer(ctx: &ReducerContext, seats: Vec<BattlegroundQueuePlayer>) {
    for seat in seats {
        ctx.db.game_battleground_queue_player().insert(seat);
    }
}

/// Keep the invitation counted until the Character's Transfer imports. A
/// refused World Port leaves the same slot available for a second answer.
pub(crate) fn reserve(
    ctx: &ReducerContext,
    actor: Applicant,
    kind: u8,
    source: spacetimedb::Identity,
    connection: u128,
) {
    use notify::route::{self, Admit, Message};
    let Some(mut row) = row_of(ctx, actor.guid, kind) else {
        return;
    };
    let Some(group) = ctx
        .db
        .game_battleground_queue_group()
        .id()
        .find(row.group_id)
    else {
        return;
    };
    let Some(battle) = battleground_of(ctx, &group) else {
        return;
    };
    let Some(template) = super::template(ctx, kind) else {
        return;
    };
    let Some(side) = Side::from_index(group.side) else {
        return;
    };
    let Some(start) = battle::start_position(ctx, &template, side) else {
        return;
    };
    let now = now_micros(ctx);
    if row.offline_since_micros != 0
        || battle.kind != kind
        || battle.bracket != group.bracket
        || Side::of_race(actor.race) != side
    {
        return;
    }
    if actor.deserter {
        notify::group_joined(ctx, actor.guid, group_join::DESERTERS);
    }
    if now >= group.invite_expires_micros
        || actor.deserter
        || shared::bracket_of(template.min_level, actor.level) != Some(group.bracket)
        || u32::from(battle.status) == status::WAIT_LEAVE
    {
        leave(ctx, actor.guid, kind, true);
        return;
    }
    let player = battle::entrant(&battle, side, &row);
    let status = lyracore_protocol::codec::build_battlefield_status(&battle::inside_status(
        &battle, &player, now,
    ))
    .1;
    row.admitted_from = Some(source);
    row.admitted_connection = connection;
    // A timely answer has a separate World Port deadline, as for dungeon admission.
    row.admitted_until_micros = now.saturating_add(60_000_000);
    let expires = row.admitted_until_micros;
    ctx.db.game_battleground_queue_player().id().update(row);
    route::admit(
        ctx,
        source,
        Message::Admit(Admit {
            guid: actor.guid,
            connection,
            map: battle.map_id,
            instance: battle.instance_id,
            expires,
            x: start.x,
            y: start.y,
            z: start.z,
            o: start.o,
            status,
        }),
    );
}

pub(crate) fn refused_port(
    ctx: &ReducerContext,
    source: spacetimedb::Identity,
    port: &notify::route::Admit,
) {
    let Some(kind) = shared::kind_of_map(port.map) else {
        return;
    };
    let Some(mut row) = row_of(ctx, port.guid, kind) else {
        return;
    };
    if row.admitted_from == Some(source)
        && row.admitted_connection == port.connection
        && row.admitted_until_micros == port.expires
    {
        row.admitted_from = None;
        row.admitted_until_micros = 0;
        ctx.db.game_battleground_queue_player().id().update(row);
    }
}

fn matches_admission(
    reserved: (Option<spacetimedb::Identity>, u128, u64),
    arrival: (spacetimedb::Identity, u128, u64),
    now: i64,
    deadline: i64,
) -> bool {
    arrival.2 != 0 && reserved == (Some(arrival.0), arrival.1, arrival.2) && now < deadline
}

pub(crate) fn imported(
    ctx: &ReducerContext,
    guid: u64,
    connection: u128,
    map: u32,
    instance: u64,
) -> Result<(), String> {
    use super::tables::game_battleground_player;
    let Some(kind) = shared::kind_of_map(map) else {
        return Ok(());
    };
    let row = row_of(ctx, guid, kind).ok_or("no battleground invitation")?;
    let group = ctx
        .db
        .game_battleground_queue_group()
        .id()
        .find(row.group_id)
        .ok_or("no battleground queue group")?;
    let battle = battleground_of(ctx, &group).ok_or("battleground ended")?;
    if !matches_admission(
        (
            row.admitted_from,
            row.admitted_connection,
            group.invited_instance,
        ),
        (ctx.sender(), connection, instance),
        now_micros(ctx),
        row.admitted_until_micros,
    ) || row.offline_since_micros != 0
        || battle.map_id != map
        || battle.bracket != group.bracket
        || u32::from(battle.status) == status::WAIT_LEAVE
    {
        return Err("battleground admission is missing or expired".into());
    }
    let side = Side::from_index(group.side).ok_or("invalid battleground side")?;
    ctx.db
        .game_battleground_player()
        .insert(battle::entrant(&battle, side, &row));
    unseat(ctx, &row);
    Ok(())
}

/// CMSG_BATTLEFIELD_PORT with action 1, as vmangos `HandleBattleFieldPortOpcode`.
pub(super) fn accept(
    ctx: &ReducerContext,
    character_guid: u64,
    kind: u8,
) -> Result<(), crate::actor::ActionRefusal> {
    let Some(row) = row_of(ctx, character_guid, kind) else {
        return Ok(());
    };
    let Some(group) = ctx
        .db
        .game_battleground_queue_group()
        .id()
        .find(row.group_id)
    else {
        return Ok(());
    };
    if group.invited_instance == 0 || row.offline_since_micros != 0 {
        return Ok(());
    }
    // The answer can arrive between the deadline and the next queue tick.
    if now_micros(ctx) >= group.invite_expires_micros {
        leave(ctx, character_guid, kind, true);
        return Ok(());
    }
    let (Some(battleground), Some(template)) =
        (battleground_of(ctx, &group), super::template(ctx, kind))
    else {
        return Ok(());
    };
    if battleground.kind != kind || battleground.bracket != group.bracket {
        return Ok(());
    }
    let Some(character) = crate::helpers::character_by_guid(ctx, character_guid) else {
        return Ok(());
    };
    let deserts = deserter(ctx, character_guid);
    if deserts {
        notify::group_joined(ctx, character_guid, group_join::DESERTERS);
    }
    let (_, highest) =
        shared::bracket_levels(template.min_level, template.max_level, battleground.bracket);
    if deserts || character.level > highest || u32::from(battleground.status) == status::WAIT_LEAVE
    {
        leave(ctx, character_guid, kind, true);
        return Ok(());
    }
    if battle::admit(ctx, &battleground, &template, &group, &row)? {
        unseat(ctx, &row);
    }
    Ok(())
}

pub(super) fn setting(ctx: &ReducerContext, key: &str, default: u32) -> u32 {
    use crate::package_config::game_package_config;
    ctx.db
        .game_package_config()
        .by_package_key()
        .filter(("battlegrounds", key))
        .next()
        .and_then(|row| match row.value.as_str() {
            value if value.eq_ignore_ascii_case("true") => Some(1),
            value if value.eq_ignore_ascii_case("false") => Some(0),
            value => value.parse().ok(),
        })
        .unwrap_or(default)
}

fn queue_announcement(
    world: bool,
    name: &str,
    (low, high): (u8, u8),
    [alliance, horde]: [u32; 2],
    minimum: u32,
) -> String {
    let a = minimum.saturating_sub(alliance);
    let h = minimum.saturating_sub(horde);
    if world {
        format!("|cffff0000[BG Queue Announcer]:|r {name} -- [{low}-{high}] A: {alliance}/{a}, H: {horde}/{h}|r")
    } else {
        format!("Queue status for {name} (Lvl: {low} to {high})\nQueued alliances: {alliance} (Need at least {a} more)\nQueued hordes: {horde} (Need at least {h} more)")
    }
}

#[derive(Default)]
struct Waiting {
    normal: [Vec<QueuedGroup>; 2],
    reserved: [Vec<QueuedGroup>; 2],
    heads: [Option<BattlegroundQueueGroup>; 2],
}

fn waiting(ctx: &ReducerContext, kind: u8, bracket: u8) -> Waiting {
    let mut queues = Waiting::default();
    for group in groups(ctx, kind, bracket) {
        let side = usize::from(group.side.min(1));
        if group.invited_instance == 0 {
            let queue = if group.premade {
                &mut queues.reserved
            } else {
                &mut queues.normal
            };
            queue[side].push(QueuedGroup {
                id: group.id,
                size: member_count(ctx, group.id),
                wanted_instance: group.wanted_instance,
            });
        }
        if group.premade {
            queues.heads[side].get_or_insert(group);
        }
    }
    queues
}

/// vmangos `InviteGroupToBG`: the entry holds its places for `INVITE_ACCEPT_WAIT_MS`.
fn invite(ctx: &ReducerContext, group_id: u64, battleground: &Battleground, now: i64) {
    let table = ctx.db.game_battleground_queue_group();
    let Some(mut group) = table
        .id()
        .find(group_id)
        .filter(|g| g.invited_instance == 0)
    else {
        return;
    };
    group.invited_instance = battleground.instance_id;
    group.invite_expires_micros = now + i64::from(shared::INVITE_ACCEPT_WAIT_MS) * 1000;
    let group = table.id().update(group);
    for row in members(ctx, group.id) {
        if row.offline_since_micros != 0 {
            continue;
        }
        record_wait(ctx, &group, now);
        notify::status(
            ctx,
            row.character_guid,
            &queued_status(ctx, &row, &group, battleground.map_id, now),
        );
    }
}

/// vmangos BattleGround.RandomizeQueues, off by default.
#[reducer]
pub fn operator_set_battleground_queue_randomization(
    ctx: &ReducerContext,
    enabled: bool,
) -> Result<(), String> {
    super::tables::configure_queue(ctx, |settings| settings.randomize = enabled)
}

/// vmangos ships Battleground.InvitationType = 1.
#[reducer]
pub fn operator_set_battleground_balanced_invitations(
    ctx: &ReducerContext,
    enabled: bool,
) -> Result<(), String> {
    super::tables::configure_queue(ctx, |settings| settings.balanced_invitations = enabled)
}

fn shuffle_sides(sides: &mut [Vec<QueuedGroup>; 2], seed: u64) {
    // CheckFreeSlots initializes both sides' generators with the same seed.
    for side in sides {
        side.shuffle(&mut StdRng::seed_from_u64(seed));
    }
}

fn premade_wait(ctx: &ReducerContext) -> u32 {
    setting(ctx, "BattleGround.PremadeGroupWaitForMatch", 0)
}

fn premade_size(ctx: &ReducerContext) -> u32 {
    setting(
        ctx,
        "BattleGround.PremadeQueue.MinGroupSize",
        shared::PREMADE_MIN_SIZE,
    )
}

fn release_premade(size: u32, min: u32, waited_ms: u32, wait_ms: u32) -> bool {
    size < min || waited_ms > wait_ms
}

fn select_match(
    ctx: &ReducerContext,
    template: &BattlegroundTemplate,
    settings: &BattlegroundQueueSettings,
    queues: Waiting,
) -> Option<[shared::Selected; 2]> {
    let testing = cfg!(feature = "debug_reducers") && settings.testing;
    let min = if testing {
        1
    } else {
        template.min_players_per_team
    };
    let mut max = template.max_players_per_team;
    let wait_ms = premade_wait(ctx);
    let size = premade_size(ctx);
    let Waiting {
        mut normal,
        reserved,
        heads,
    } = queues;
    if template.kind == shared::ALTERAC_VALLEY && !testing {
        let minimum = setting(ctx, "Alterac.MinPlayersInQueue", 0);
        if minimum != 0 {
            if normal.iter().any(|side| side.len() < minimum as usize) {
                return None;
            }
            shuffle_sides(&mut normal, ctx.random());
        }
        let initial = setting(ctx, "Alterac.InitMaxPlayers", 0);
        if initial > template.min_players_per_team && initial < max {
            max = initial;
        }
    }
    if let Some(picked) = shared::premade_match(
        [&reserved[0], &reserved[1]],
        [&normal[0], &normal[1]],
        min,
        max,
        testing,
        size,
    ) {
        return Some(picked);
    }
    // Only the first group on each side may move, and an invited head blocks the next group.
    let now = now_micros(ctx);
    for (side, head) in heads.into_iter().enumerate() {
        let Some(mut group) = head.filter(|g| g.invited_instance == 0) else {
            continue;
        };
        let queued = reserved[side][0];
        if release_premade(
            queued.size,
            min,
            elapsed_ms(group.joined_micros, now),
            wait_ms,
        ) {
            group.premade = false;
            group.normal_since_micros = now;
            ctx.db.game_battleground_queue_group().id().update(group);
            normal[side].push(queued);
        }
    }
    shared::normal_match(
        [&normal[0], &normal[1]],
        min,
        max,
        testing,
        settings.balanced_invitations,
    )
}

/// vmangos `BattleGroundQueue::Update`: fills running battlegrounds, then starts a new one.
pub(super) fn update(ctx: &ReducerContext, template: &BattlegroundTemplate, bracket: u8) {
    let settings = super::tables::queue_settings(ctx);
    let queues = fill_running(ctx, template, bracket, &settings);
    let Some(picked) = select_match(ctx, template, &settings, queues) else {
        return;
    };
    let battleground = match battle::create(ctx, template, bracket) {
        Ok(battleground) => battleground,
        Err(reason) => {
            spacetimedb::log::error!(
                "battleground type {} bracket {bracket} did not start: {reason}",
                template.kind
            );
            return;
        }
    };
    let now = now_micros(ctx);
    for group_id in picked.iter().flat_map(|side| side.group_ids()) {
        invite(ctx, group_id, &battleground, now);
    }
    fill_running(ctx, template, bracket, &settings);
}

/// vmangos `CheckFreeSlots`: newest battleground first.
fn fill_running(
    ctx: &ReducerContext,
    template: &BattlegroundTemplate,
    bracket: u8,
    settings: &BattlegroundQueueSettings,
) -> Waiting {
    let mut queues = waiting(ctx, template.kind, bracket);
    let sides = &mut queues.normal;
    if settings.randomize {
        shuffle_sides(sides, ctx.random());
    }
    let mut running: Vec<Battleground> = ctx
        .db
        .game_battleground()
        .by_kind()
        .filter(template.kind)
        .filter(|battleground| {
            battleground.bracket == bracket
                && matches!(
                    u32::from(battleground.status),
                    status::WAIT_JOIN | status::IN_PROGRESS
                )
        })
        .collect();
    running.sort_unstable_by_key(|battleground| std::cmp::Reverse(battleground.instance_id));
    let now = now_micros(ctx);
    for battleground in running {
        let inside = battle::entered_counts(ctx, battleground.instance_id);
        if inside[0] + inside[1] >= template.max_players_per_team * 2 {
            continue;
        }
        let held = battle::held_places(ctx, &battleground);
        let picked = shared::fill_free_places(
            [&sides[0], &sides[1]],
            held.map(|count| template.max_players_per_team.saturating_sub(count)),
            battleground.client_instance,
            settings.balanced_invitations,
        );
        for (waiting, selected) in sides.iter_mut().zip(picked) {
            waiting.retain(|group| !selected.group_ids().any(|id| id == group.id));
            for group_id in selected.group_ids() {
                invite(ctx, group_id, &battleground, now);
            }
        }
    }
    queues
}

pub(super) fn tick(ctx: &ReducerContext, now: i64) {
    let remind_after = i64::from(shared::INVITATION_REMIND_MS) * 1000;
    let wait = i64::from(shared::INVITE_ACCEPT_WAIT_MS) * 1000;
    let invited: Vec<BattlegroundQueueGroup> = ctx
        .db
        .game_battleground_queue_group()
        .by_invitation()
        .filter(1u64..)
        .collect();
    for group in invited {
        let battleground = battleground_of(ctx, &group);
        let over = battleground
            .as_ref()
            .is_none_or(|battleground| u32::from(battleground.status) == status::WAIT_LEAVE);
        if over || now >= group.invite_expires_micros {
            // BGQueueRemoveEvent runs only for online players. A match ending
            // releases everyone, even during the offline grace period.
            let mut released = false;
            for row in members(ctx, group.id) {
                if !over && (row.offline_since_micros != 0 || now < row.admitted_until_micros) {
                    continue;
                }
                unseat(ctx, &row);
                released = true;
                notify::status_none(ctx, row.character_guid, row.queue_slot);
            }
            if released && !over {
                if let Some(template) = super::template(ctx, group.kind) {
                    update(ctx, &template, group.bracket);
                }
            }
            continue;
        }
        if now < group.invite_expires_micros - wait + remind_after {
            continue;
        }
        let map_id = battleground.map_or(0, |battleground| battleground.map_id);
        for mut row in members(ctx, group.id) {
            if row.reminded || row.offline_since_micros != 0 || now < row.admitted_until_micros {
                continue;
            }
            row.reminded = true;
            let row = ctx.db.game_battleground_queue_player().id().update(row);
            notify::status(
                ctx,
                row.character_guid,
                &queued_status(ctx, &row, &group, map_id, now),
            );
        }
    }
    let offline_limit = i64::from(shared::OFFLINE_QUEUE_MS) * 1000;
    let gone: Vec<BattlegroundQueuePlayer> = ctx
        .db
        .game_battleground_queue_player()
        .by_offline_since()
        .filter(1i64..(now - offline_limit).max(1))
        .collect();
    for row in gone {
        leave(ctx, row.character_guid, row.kind, false);
    }
}

/// The Character's World Session ended; it keeps its places for `OFFLINE_QUEUE_MS`.
pub(crate) fn session_ended(ctx: &ReducerContext, character_guid: u64) {
    let rows = rows_of(ctx, character_guid);
    if rows.is_empty() {
        ctx.db
            .game_battleground_entry_point()
            .character_guid()
            .delete(character_guid);
        return;
    }
    let now = now_micros(ctx);
    for mut row in rows {
        row.offline_since_micros = now;
        row.admitted_from = None;
        row.admitted_until_micros = 0;
        ctx.db.game_battleground_queue_player().id().update(row);
    }
}

/// A restart ended every World Session, also those of Characters on other Shards that queued here.
pub(super) fn restarted(ctx: &ReducerContext) {
    let places = ctx.db.game_battleground_queue_player();
    let points = ctx.db.game_battleground_entry_point();
    let queued = places.by_offline_since().filter(0i64);
    let without_a_place = points
        .iter()
        .filter(|point| rows_of(ctx, point.character_guid).is_empty());
    let characters: BTreeSet<u64> = queued
        .map(|place| place.character_guid)
        .chain(without_a_place.map(|point| point.character_guid))
        .collect();
    for guid in characters {
        session_ended(ctx, guid);
    }
}

pub(super) fn session_began(ctx: &ReducerContext, character_guid: u64) {
    let now = now_micros(ctx);
    // PlayerLoggedIn rebuilds slots in queue type order, restoring only the
    // removal event for an existing invitation. New invitations still remind.
    let mut rows = rows_of(ctx, character_guid);
    rows.sort_unstable_by_key(|row| row.kind);
    for (slot, mut row) in rows.into_iter().enumerate() {
        row.queue_slot = slot as u8;
        row.offline_since_micros = 0;
        let group = ctx
            .db
            .game_battleground_queue_group()
            .id()
            .find(row.group_id);
        if let (Some(group), Some(map_id)) = (group, shared::map_of(row.kind)) {
            row.reminded = group.invited_instance != 0;
            let row = ctx.db.game_battleground_queue_player().id().update(row);
            notify::status(
                ctx,
                character_guid,
                &waiting_status(ctx, &row, &group, map_id, now),
            );
        }
    }
}

pub(crate) fn level_changed(ctx: &ReducerContext, character_guid: u64, level: u8) {
    for row in rows_of(ctx, character_guid) {
        let queued_in = ctx
            .db
            .game_battleground_queue_group()
            .id()
            .find(row.group_id)
            .map(|group| group.bracket);
        let fits = super::template(ctx, row.kind)
            .and_then(|template| shared::bracket_of(template.min_level, level));
        if queued_in != fits {
            leave(ctx, character_guid, row.kind, true);
        }
    }
}

pub(crate) fn forget_character(ctx: &ReducerContext, character_guid: u64) {
    for row in rows_of(ctx, character_guid) {
        leave(ctx, character_guid, row.kind, false);
    }
}

#[cfg_attr(not(feature = "debug_reducers"), allow(dead_code))]
pub(super) fn accept_sessionless(ctx: &ReducerContext) -> Result<(), crate::actor::ActionRefusal> {
    let seats: Vec<BattlegroundQueuePlayer> =
        ctx.db.game_battleground_queue_player().iter().collect();
    for row in seats {
        if !crate::native::has_world_session(ctx, row.character_guid) {
            accept(ctx, row.character_guid, row.kind)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_accepting_world_session_can_import_before_the_port_deadline() {
        let world = spacetimedb::Identity::from_byte_array([1; 32]);
        let other = spacetimedb::Identity::from_byte_array([2; 32]);
        let reservation = (Some(world), 7, 44);
        let arrival = (world, 7, 44);
        assert!(matches_admission(reservation, arrival, 99, 100));
        assert!(!matches_admission(reservation, arrival, 100, 100));
        assert!(!matches_admission(reservation, (other, 7, 44), 99, 100));
        assert!(!matches_admission(reservation, (world, 8, 44), 99, 100));
        assert!(!matches_admission(reservation, (world, 7, 45), 99, 100));
        assert!(!matches_admission((None, 7, 44), arrival, 99, 100));
        assert!(!matches_admission(
            (Some(world), 7, 0),
            (world, 7, 0),
            99,
            100
        ));
    }

    #[test]
    fn announcer_reports_shortfall_without_underflow_for_a_full_team() {
        let line = |world| queue_announcement(world, "Warsong Gulch", (10, 19), [5, 1], 4);
        assert_eq!(
            line(true),
            "|cffff0000[BG Queue Announcer]:|r Warsong Gulch -- [10-19] A: 5/0, H: 1/3|r"
        );
        assert_eq!(line(false),"Queue status for Warsong Gulch (Lvl: 10 to 19)\nQueued alliances: 5 (Need at least 0 more)\nQueued hordes: 1 (Need at least 3 more)");
    }

    #[test]
    fn premades_meet_before_timeout_and_only_release_after_the_wait_or_below_minimum() {
        let group = |id, size| QueuedGroup {
            id,
            size,
            wanted_instance: 0,
        };
        let alliance = [group(1, 6)];
        let horde = [group(2, 4)];
        let empty: &[QueuedGroup] = &[];
        assert!(
            shared::premade_match([&alliance, empty], [empty, &horde], 4, 10, false, 6).is_none()
        );
        let rivals = [group(3, 6)];
        let picked =
            shared::premade_match([&alliance, &rivals], [empty, &horde], 4, 10, false, 6).unwrap();
        assert_eq!(picked[1].group_ids().collect::<Vec<_>>(), [3]);
        assert!(!release_premade(4, 4, 30_000, 30_000));
        assert!(release_premade(4, 4, 30_001, 30_000));
        assert!(release_premade(3, 4, 0, 30_000));
        assert!(shared::normal_match([&alliance, &horde], 4, 10, false, true).is_some());
    }

    #[test]
    fn default_invitations_wait_until_the_shorter_side_is_within_two_players() {
        let group = |id, size| QueuedGroup {
            id,
            size,
            wanted_instance: 0,
        };
        let alliance = [group(1, 3), group(2, 4)];
        let horde = [group(3, 4), group(4, 1)];
        let balanced = BattlegroundQueueSettings::default().balanced_invitations;
        assert!(shared::new_match(&alliance, &horde[..1], 4, 10, false, balanced).is_none());
        let picked = shared::new_match(&alliance, &horde, 4, 10, false, balanced).unwrap();
        assert_eq!(picked[1].group_ids().collect::<Vec<_>>(), [3, 4]);
    }

    #[test]
    fn queue_randomization_moves_whole_groups_in_the_same_order_on_both_sides() {
        let groups: Vec<_> = (1..=10)
            .map(|size| QueuedGroup {
                id: u64::from(size),
                wanted_instance: size + 1,
                size,
            })
            .collect();
        let mut sides = [groups.clone(), groups.clone()];
        shuffle_sides(&mut sides, 42);
        assert_ne!(sides[0], groups);
        assert_eq!(sides[0], sides[1]);
        sides[0].sort_unstable_by_key(|group| group.id);
        assert_eq!(sides[0], groups);
    }

    #[test]
    fn battlemaster_range_excludes_the_boundary_after_both_bounding_radii() {
        assert!(within_battlemaster_range(6.25 * 6.25, 0.5, 1.0));
        assert!(!within_battlemaster_range(6.5 * 6.5, 0.5, 1.0));
        assert!(within_battlemaster_range(11.0 * 11.0, 0.5, 6.0));
    }

    #[test]
    fn portal_join_measures_from_the_saved_exit_in_three_dimensions() {
        let point = BattlegroundEntryPoint {
            character_guid: 100,
            map_id: 1,
            x: 15.0,
            y: 25.0,
            z: 30.0,
            orientation: 2.0,
        };
        let expected = Some((1, [15.0, 25.0, 30.0, 2.0]));
        assert_eq!(point.entrance_exit(1, (45.0, 65.0, 30.0), 0.5), expected);
        assert_eq!(point.entrance_exit(1, (15.0, 25.0, 80.5), 0.5), None);
        assert_eq!(point.entrance_exit(1, (45.0, 65.0, 40.0), 0.5), None);
        assert_eq!(point.entrance_exit(0, (15.0, 25.0, 30.0), 0.5), None);
    }
}
