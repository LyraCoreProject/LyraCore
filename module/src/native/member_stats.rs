use lyracore_protocol::codec::{self, member_status, MemberStatsPacket};
use spacetimedb::{
    log, reducer, table, ConnectionId, ReducerContext, ScheduleAt, SpacetimeType, Table,
    TimeDuration,
};

use super::{game_native_player, Rollback};
use crate::game_aura;
use crate::game_hunter_pet_protocol;
use crate::{game_creature_template, game_world_entity};

#[derive(SpacetimeType, Clone)]
pub struct MemberAura {
    slot: u8,
    spell_id: u32,
}

#[derive(SpacetimeType, Clone)]
pub struct MemberPet {
    guid: u64,
    name: String,
    display_id: u32,
    health: u32,
    max_health: u32,
    power: u32,
    max_power: u32,
    unit_bytes_0: u32,
    auras: Vec<MemberAura>,
}

#[derive(SpacetimeType, Clone)]
pub struct MemberEntity {
    health: u32,
    max_health: u32,
    power: u32,
    max_power: u32,
    unit_bytes_0: u32,
    level: u32,
    zone_id: u32,
    x: f32,
    y: f32,
    dead: bool,
    player_flags: u32,
    auras: Vec<MemberAura>,
    pet: Option<MemberPet>,
}

// This snapshot is persisted in both party tables and exchanged between shards.
// Reserve an unused bit here only. Old snapshots have it clear, even when the
// player requested PvP but the unit was not yet flagged.
const SNAPSHOT_PVP: u32 = 1 << 31;
// Two more snapshot-only bits carry the preferred tree plus one. Zero
// preserves class matching for reports written before trees were included.
const SNAPSHOT_TREE: u32 = 3 << 29;
// A World reports temporary battleground membership to the Realm leader election.
// Like the tree, this bit belongs only to the snapshot, never the wire flags.
const SNAPSHOT_IN_BATTLE_RAID: u32 = 1 << 28;

pub(crate) fn in_battle_raid(ctx: &ReducerContext, guid: u64) -> bool {
    use super::realm_party::game_party_character;
    ctx.db
        .game_party_character()
        .guid()
        .find(guid)
        .and_then(|c| c.stats)
        .is_some_and(|s| s.player_flags & SNAPSHOT_IN_BATTLE_RAID != 0)
}

fn with_tree(flags: u32, tree: Option<u8>) -> u32 {
    let encoded = tree
        .filter(|&tree| tree < 3)
        .map_or(0, |tree| u32::from(tree) + 1);
    (flags & !SNAPSHOT_TREE) | (encoded << 29)
}

fn reported_tree(flags: u32) -> Option<u8> {
    (((flags & SNAPSHOT_TREE) >> 29) as u8).checked_sub(1)
}

pub(crate) fn battle_raid_changed(ctx: &ReducerContext, guid: u64) {
    if crate::peer::realm_shard(ctx).is_some() && super::has_world_session(ctx, guid) {
        super::realm_party::presence(ctx, guid, true);
    }
}

pub(crate) fn talents_changed(ctx: &ReducerContext, guid: u64) {
    super::realm_party::presence(ctx, guid, true);
}

pub(crate) fn party_tree(ctx: &ReducerContext, guid: u64) -> Option<u8> {
    use super::realm_party::game_party_character;
    let character = ctx.db.game_party_character().guid().find(guid)?;
    reported_tree(character.stats?.player_flags)
}

fn snapshot_flags(flags: u32, pvp: bool) -> u32 {
    (flags & !SNAPSHOT_PVP) | if pvp { SNAPSHOT_PVP } else { 0 }
}

impl MemberEntity {
    pub(super) fn battleground_eligibility(&self) -> (u8, bool) {
        (
            self.level.min(u32::from(u8::MAX)) as u8,
            self.auras
                .iter()
                .any(|aura| aura.spell_id == lyracore_shared::battleground::DESERTER_SPELL),
        )
    }

    pub(super) fn alive(&self) -> bool {
        !self.dead
    }

    pub(super) fn friend_online(&self, class: u8, chat_tag: u8) -> codec::FriendOnline {
        codec::FriendOnline {
            away: match chat_tag {
                1 => lyracore_protocol::AwayStatus::Afk,
                2 => lyracore_protocol::AwayStatus::Dnd,
                _ => lyracore_protocol::AwayStatus::None,
            },
            zone_id: self.zone_id,
            level: self.level.min(u32::from(u8::MAX)) as u8,
            class,
        }
    }
}

#[derive(SpacetimeType, Clone)]
pub struct MemberSnapshot {
    guid: u64,
    entity: Option<MemberEntity>,
}

#[table(
    accessor = game_native_member_stats,
    name = "volatile_game_native_member_stats",
    scheduled(tick_native_member_stats),
)]
pub struct NativeMemberStats {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub scheduled_at: ScheduleAt,
    #[unique]
    pub connection_id: ConnectionId,
    #[unique]
    pub owner_guid: u64,
    // The owner's last heartbeat and the last reports for non-local mates.
    pub snapshots: Vec<MemberSnapshot>,
}

crate::outside_table_catalog!(game_native_member_stats);

crate::character_owned!(delete, fn sweep_delete_game_native_member_stats(ctx, character_guid) {
    ctx.db.game_native_member_stats().owner_guid().delete(character_guid);
});

// Member snapshots describe packets sent on one native connection.
crate::character_owned!(not_transported, fn sweep_transfer_game_native_member_stats());

fn next_heartbeat(ctx: &ReducerContext, entered: Option<i64>) -> ScheduleAt {
    use crate::spell::delayed_script::{next_unit_update, HEARTBEAT_MICROS};
    let now = crate::time::now(ctx);
    let micros = now.to_micros_since_unix_epoch();
    let entered = entered.unwrap_or(micros);
    let delay = next_unit_update(entered, micros, HEARTBEAT_MICROS);
    crate::time::schedule_time(ctx, now + TimeDuration::from_micros(delay))
}

pub(super) fn start(
    ctx: &ReducerContext,
    connection_id: ConnectionId,
    owner_guid: u64,
    entered: impl FnOnce() -> Option<i64>,
) {
    let records = ctx.db.game_native_member_stats();
    if records.connection_id().find(connection_id).is_none() {
        records.insert(NativeMemberStats {
            id: 0,
            scheduled_at: next_heartbeat(ctx, entered()),
            connection_id,
            owner_guid,
            snapshots: Vec::new(),
        });
    }
}

pub(super) fn stop(ctx: &ReducerContext, connection_id: ConnectionId) {
    ctx.db
        .game_native_member_stats()
        .connection_id()
        .delete(connection_id);
}

fn mates(ctx: &ReducerContext, guid: u64) -> Result<Vec<u64>, crate::Refusal> {
    if let Some(side) = crate::battleground::raid_mates(ctx, guid) {
        return Ok(side);
    }
    let Some((member, group)) = crate::group::checked_group_membership(ctx, guid)
        .map_err(|cause| format!("member stats for {guid}: {cause:?}"))?
    else {
        return Ok(Vec::new());
    };
    let members =
        crate::group::bounded_roster(ctx, member.group_id, crate::group::group_kind_of(&group))
            .ok_or_else(|| format!("group {} exceeds its member limit", member.group_id))?;
    Ok(members
        .into_iter()
        .map(|member| member.character_guid)
        .filter(|member| *member != guid)
        .collect())
}

enum Presence {
    Live(MemberEntity),
    Loading,
    Offline,
}

fn presence(ctx: &ReducerContext, guid: u64) -> Presence {
    if super::is_world_porting(ctx, guid) {
        return Presence::Loading;
    }
    let unit = ctx.db.game_world_entity().guid().find(guid);
    presence_of(ctx, guid, unit.as_ref())
}

fn presence_of(ctx: &ReducerContext, guid: u64, unit: Option<&crate::WorldEntity>) -> Presence {
    match unit.map(|entity| (crate::world::position(ctx, entity), entity)) {
        Some((at, entity)) => Presence::Live(MemberEntity {
            health: entity.health,
            max_health: entity.max_health,
            power: entity.power,
            max_power: entity.max_power,
            unit_bytes_0: entity.unit_bytes_0,
            level: entity.level,
            zone_id: entity.zone_id,
            x: at.x,
            y: at.y,
            dead: entity.dead,
            player_flags: snapshot_flags(entity.player_flags, crate::pvp::is_flagged(entity)),
            auras: auras(ctx, guid),
            pet: pet(ctx, guid),
        }),
        None => match super::realm_party::online_character(ctx, guid) {
            Some(character) => character.stats.map_or(Presence::Loading, Presence::Live),
            None => Presence::Offline,
        },
    }
}

pub(super) fn snapshot(ctx: &ReducerContext, guid: u64) -> Option<MemberEntity> {
    let unit = ctx.db.game_world_entity().guid().find(guid)?;
    if super::is_world_porting(ctx, guid) {
        return None;
    }
    match presence_of(ctx, guid, Some(&unit)) {
        Presence::Live(mut entity) => {
            entity.player_flags = with_tree(
                entity.player_flags,
                crate::meeting_stone::talent_tree(ctx, guid),
            );
            if crate::battleground::raid::member(ctx, guid).is_some() {
                entity.player_flags |= SNAPSHOT_IN_BATTLE_RAID;
            }
            Some(entity)
        }
        _ => None,
    }
}

fn auras(ctx: &ReducerContext, guid: u64) -> Vec<MemberAura> {
    ctx.db
        .game_aura()
        .by_target()
        .filter(guid)
        .filter(|aura| aura.slot < 48)
        .map(|aura| MemberAura {
            slot: aura.slot,
            spell_id: aura.spell_id,
        })
        .collect()
}

fn pet(ctx: &ReducerContext, guid: u64) -> Option<MemberPet> {
    let pet = crate::creatures::pet_of(ctx, guid)?;
    let pet_guid = pet.guid;
    let name = ctx
        .db
        .game_hunter_pet_protocol()
        .by_owner()
        .filter(guid)
        .find(|hunter| hunter.live_pet_guid == pet_guid)
        .map(|hunter| hunter.name)
        .or_else(|| crate::creatures::pet_spell::demon_identity(ctx, &pet).map(|(_, name, _)| name))
        .or_else(|| {
            ctx.db
                .game_creature_template()
                .entry()
                .find(pet.entry)
                .map(|template| template.name)
        })
        .unwrap_or_default();
    Some(MemberPet {
        guid: pet.guid,
        name,
        display_id: pet.display_id,
        health: pet.health,
        max_health: pet.max_health,
        power: pet.power,
        max_power: pet.max_power,
        unit_bytes_0: pet.unit_bytes_0,
        auras: auras(ctx, pet_guid),
    })
}

impl MemberEntity {
    fn stats(&self) -> codec::MemberStats {
        let auras = |auras: &[MemberAura]| {
            auras
                .iter()
                .map(|aura| codec::MemberAuraSlot {
                    slot: aura.slot,
                    spell_id: aura.spell_id,
                })
                .collect()
        };
        codec::MemberStats::from_entity(&codec::MemberEntity {
            health: self.health,
            max_health: self.max_health,
            power: self.power,
            max_power: self.max_power,
            unit_bytes_0: self.unit_bytes_0,
            level: self.level,
            zone_id: self.zone_id,
            x: self.x,
            y: self.y,
            dead: self.dead,
            pvp: self.player_flags & SNAPSHOT_PVP != 0,
            player_flags: self.player_flags
                & !(SNAPSHOT_PVP | SNAPSHOT_TREE | SNAPSHOT_IN_BATTLE_RAID),
            auras: auras(&self.auras),
            pet: self.pet.as_ref().map(|pet| codec::MemberPetEntity {
                guid: pet.guid,
                name: pet.name.clone(),
                display_id: pet.display_id,
                health: pet.health,
                max_health: pet.max_health,
                power: pet.power,
                max_power: pet.max_power,
                unit_bytes_0: pet.unit_bytes_0,
                auras: auras(&pet.auras),
            }),
        })
    }
}

pub(super) fn request(
    ctx: &ReducerContext,
    connection: ConnectionId,
    guid: u64,
    target: u64,
) -> Result<(), Rollback> {
    let packet = if target == guid || mates(ctx, guid)?.contains(&target) {
        match presence(ctx, target) {
            Presence::Live(entity) => {
                let stats = entity.stats();
                codec::build_member_stats(
                    MemberStatsPacket::Full,
                    target,
                    codec::GroupUpdateMask::FULL,
                    None,
                    &stats,
                )
            }
            Presence::Loading => codec::build_member_status(
                MemberStatsPacket::Full,
                target,
                member_status::ONLINE | member_status::ZONE_OUT,
            ),
            Presence::Offline => {
                codec::build_member_status(MemberStatsPacket::Full, target, member_status::OFFLINE)
            }
        }
    } else {
        codec::build_member_status(MemberStatsPacket::Full, target, member_status::OFFLINE)
    };
    if let Some(mut record) = ctx
        .db
        .game_native_member_stats()
        .connection_id()
        .find(connection)
    {
        let count = record.snapshots.len();
        record
            .snapshots
            .retain(|snapshot| snapshot.guid == guid || snapshot.guid != target);
        if record.snapshots.len() != count {
            ctx.db.game_native_member_stats().id().update(record);
        }
    }
    super::send_raw(ctx, connection, packet.0, packet.1, false);
    Ok(())
}

#[reducer]
pub fn tick_native_member_stats(ctx: &ReducerContext, record: NativeMemberStats) {
    if !crate::time::scheduler_authorized(ctx) {
        return;
    }
    let Some(mut record) = ctx.db.game_native_member_stats().id().find(record.id) else {
        return;
    };
    let Some(owner) = ctx
        .db
        .game_native_player()
        .connection_id()
        .find(record.connection_id)
        .filter(|owner| owner.character_guid == record.owner_guid)
    else {
        stop(ctx, record.connection_id);
        return;
    };
    let records = ctx.db.game_native_member_stats();
    records.id().delete(record.id);
    let unit = ctx.db.game_world_entity().guid().find(owner.character_guid);
    if let Some(unit) = unit.as_ref().filter(|_| owner.teleport.is_none()) {
        match mates(ctx, owner.character_guid) {
            Ok(group) if group.is_empty() => return,
            Ok(group) => heartbeat(ctx, &mut record, &group, unit),
            Err(cause) => log::error!("{cause}"),
        }
    }
    record.id = 0;
    record.scheduled_at = next_heartbeat(ctx, unit.map(|unit| unit.world_entry_micros));
    records.insert(record);
}

// Group::UpdatePlayerOutOfRange builds one delta on the subject's heartbeat.
// Remote characters and offline members have no local heartbeat to send it.
fn heartbeat(
    ctx: &ReducerContext,
    record: &mut NativeMemberStats,
    mates: &[u64],
    unit: &crate::WorldEntity,
) {
    let owner = record.owner_guid;
    super::realm_party::presence(ctx, owner, true);
    let mut viewers = Vec::new();
    let mut sources = vec![owner];
    for &mate in mates {
        if let Some(viewer) = super::world_session(ctx, mate) {
            if viewer.teleport.is_none() {
                viewers.push((mate, viewer.connection_id));
            }
        } else if !crate::aoi::sees_unit(ctx, owner, mate) {
            sources.push(mate);
        }
    }
    update_snapshots(
        &mut record.snapshots,
        sources,
        |guid| {
            // The owner is settled and the other sources have no local World Session.
            if guid == owner {
                presence_of(ctx, owner, Some(unit))
            } else {
                let remote = ctx.db.game_world_entity().guid().find(guid);
                presence_of(ctx, guid, remote.as_ref())
            }
        },
        |guid, (opcode, body)| {
            if guid == owner {
                for &(mate, connection) in &viewers {
                    if !crate::aoi::sees_unit(ctx, mate, owner)
                        && crate::group::same_group(ctx, owner, mate)
                    {
                        super::send_raw(ctx, connection, opcode, body.clone(), false);
                    }
                }
            } else {
                super::send_raw(ctx, record.connection_id, opcode, body, false);
            }
        },
    );
}

fn update_snapshots(
    snapshots: &mut Vec<MemberSnapshot>,
    mut sources: Vec<u64>,
    mut presence: impl FnMut(u64) -> Presence,
    mut send: impl FnMut(u64, (u16, Vec<u8>)),
) {
    // Keep unchanged snapshots in place and append deltas in source order.
    let mut unchanged = std::collections::HashSet::new();
    sources.retain(|&guid| unchanged.insert(guid));
    let previous: std::collections::HashMap<_, _> = snapshots
        .iter()
        .map(|snapshot| (snapshot.guid, snapshot))
        .collect();
    let mut changed = Vec::new();
    for guid in sources {
        let previous = previous.get(&guid);
        let (entity, packet) = match presence(guid) {
            Presence::Loading => continue,
            Presence::Offline => {
                if previous.is_some_and(|previous| previous.entity.is_none()) {
                    continue;
                }
                (
                    None,
                    Some(codec::build_member_status(
                        MemberStatsPacket::Changed,
                        guid,
                        member_status::OFFLINE,
                    )),
                )
            }
            Presence::Live(entity) => {
                let current = entity.stats();
                let previous = previous
                    .and_then(|snapshot| snapshot.entity.as_ref())
                    .map(MemberEntity::stats);
                let delta = codec::stats_delta(previous.as_ref(), &current);
                let packet = (!delta.is_empty()).then(|| {
                    codec::build_member_stats(
                        MemberStatsPacket::Changed,
                        guid,
                        delta,
                        previous.as_ref(),
                        &current,
                    )
                });
                (Some(entity), packet)
            }
        };
        if let Some(packet) = packet {
            send(guid, packet);
            unchanged.remove(&guid);
            changed.push(MemberSnapshot { guid, entity });
        }
    }
    snapshots.retain(|snapshot| unchanged.contains(&snapshot.guid));
    snapshots.extend(changed);
}

#[cfg(test)]
mod tests {
    use super::*;
    use lyracore_shared::constants::player_flags;

    #[test]
    fn repeated_remote_slots_send_one_offline_delta_and_keep_one_snapshot() {
        let mut snapshots = Vec::new();
        let mut packets = Vec::new();
        for _ in 0..2 {
            update_snapshots(
                &mut snapshots,
                vec![9, 2, 9],
                |_| Presence::Offline,
                |guid, packet| packets.push((guid, packet)),
            );
            assert_eq!(snapshots.iter().map(|s| s.guid).collect::<Vec<_>>(), [9, 2]);
            assert!(snapshots.iter().all(|s| s.entity.is_none()));
            assert_eq!(
                packets,
                [9, 2].map(|guid| (
                    guid,
                    codec::build_member_status(
                        MemberStatsPacket::Changed,
                        guid,
                        member_status::OFFLINE,
                    )
                ))
            );
        }
    }

    #[test]
    fn premade_member_reports_keep_all_three_trees_and_legacy_class_matching() {
        let flags = snapshot_flags(player_flags::FFA_PVP, true);
        assert_eq!(reported_tree(flags), None);
        for tree in 0..3 {
            let report = with_tree(flags, Some(tree));
            assert_eq!(reported_tree(report), Some(tree));
            assert_eq!(report & !SNAPSHOT_TREE, flags);
            assert_eq!(with_tree(report, None), flags);
        }
    }

    #[test]
    fn snapshot_pvp_is_independent_of_desired_and_ffa_flags() {
        let flags = player_flags::PVP_DESIRED | player_flags::FFA_PVP;
        assert_eq!(snapshot_flags(flags, false), flags);
        let active = snapshot_flags(flags, true);
        assert_eq!(active & !SNAPSHOT_PVP, flags);
        assert_ne!(active & SNAPSHOT_PVP, 0);
        assert_eq!(snapshot_flags(active, false), flags);
    }
}
