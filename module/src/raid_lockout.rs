//! Before changing Raid Lockouts or the Raid Reset, read docs/instance-lifecycle.md#raid-lockouts.

use lyracore_shared::constants::creature_traits;
use spacetimedb::{log, reducer, table, Identity, ReducerContext, ScheduleAt, Table, TimeDuration};

use crate::{game_creature_template, game_map, game_world_entity, GameMap, WorldEntity};

const DAY_MICROS: i64 = 86_400_000_000;
/// vmangos `Instance.ResetTimeHour` default 4, read on whole UTC days.
const RESET_HOUR_MICROS: i64 = 4 * 3_600_000_000;
/// vmangos `resetEventTypeDelay` of RESET_EVENT_INFORM_1 to INFORM_LAST, in seconds before the reset.
const RESET_NOTICES_SECS: [i64; 4] = [3_600, 900, 300, 60];
/// vmangos resets a map at its INFORM_LAST notice, a minute before the time the client shows.
const RESET_LEAD_MICROS: i64 = 60_000_000;

#[table(
    accessor = game_raid_lockout,
    index(accessor = by_character, btree(columns = [character_guid])),
    index(accessor = by_map, btree(columns = [map_id]))
)]
pub struct RaidLockout {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub character_guid: u64,
    pub map_id: u32,
    pub instance_id: u64,
    /// The map's Raid Reset that ends it, in Realm Clock microseconds.
    pub reset_at_micros: i64,
    #[default(None::<Identity>)]
    pub world: Option<Identity>,
}

crate::character_owned!(delete, fn sweep_delete_game_raid_lockout(ctx, character_guid) {
    let t = ctx.db.game_raid_lockout();
    for lockout in t.by_character().filter(&character_guid).collect::<Vec<_>>() {
        t.id().delete(lockout.id);
    }
});
crate::character_owned!(transfer, fn sweep_transfer_game_raid_lockout(ctx, character_guid, io) {
    table = game_raid_lockout,
    by = by_character,
    remint = id,
});

/// A raid run that a boss kill saved; the reaper keeps it until its map's Raid Reset.
#[table(
    accessor = game_instance_save,
    index(accessor = by_map, btree(columns = [map_id]))
)]
pub struct InstanceSave {
    #[primary_key]
    pub instance_id: u64,
    pub map_id: u32,
    pub reset_at_micros: i64,
}

/// Membership belongs to the save and expires with it. The Character's
/// RaidLockout travels, but a leader change can reach this host while the
/// leader is on a different World Shard.
#[table(
    accessor = game_raid_save_member,
    index(accessor = by_member, btree(columns = [member])),
    index(accessor = by_instance, btree(columns = [instance_id]))
)]
pub struct RaidSaveMember {
    #[primary_key]
    pub id: u128,
    pub member: u64,
    pub map_id: u32,
    pub instance_id: u64,
}
crate::outside_table_catalog!(game_raid_save_member);

fn remember_member(ctx: &ReducerContext, member: u64, map: u32, instance_id: u64) {
    let members = ctx.db.game_raid_save_member();
    let id = group_key(member, map);
    members.id().delete(id);
    members.insert(RaidSaveMember {
        id,
        member,
        map_id: map,
        instance_id,
    });
}

fn member_runs(
    memberships: impl Iterator<Item = (u32, u64)>,
    active: impl Fn(u32, u64) -> bool,
) -> Vec<(u32, u64)> {
    memberships.filter(|&(map, run)| active(map, run)).collect()
}

/// Local saves only. Include the travelling rows for pre-upgrade saves
/// whose members have not yet been recorded on this host.
pub(crate) fn saved_runs_here(ctx: &ReducerContext, member: u64) -> Vec<(u32, u64)> {
    let memberships = ctx
        .db
        .game_raid_save_member()
        .by_member()
        .filter(member)
        .map(|row| (row.map_id, row.instance_id));
    let carried = active_lockouts(ctx, member)
        .filter(|row| host(ctx, row) == ctx.database_identity())
        .map(|row| (row.map_id, row.instance_id));
    let mut runs = member_runs(memberships.chain(carried), |map, run| {
        save_of(ctx, map, run).is_some()
    });
    runs.sort_unstable();
    runs.dedup();
    runs
}

/// Permanent Group binds are independent of a run's temporary owner.
/// Several Groups can share a save through their leaders' personal binds.
#[table(
    accessor = game_raid_group_bind,
    index(accessor = by_group, btree(columns = [group_id])),
    index(accessor = by_instance, btree(columns = [instance_id]))
)]
pub struct RaidGroupBind {
    #[primary_key]
    pub id: u128,
    pub group_id: u64,
    pub instance_id: u64,
}

crate::outside_table_catalog!(game_raid_group_bind);

fn group_key(group: u64, map: u32) -> u128 {
    (u128::from(group) << 32) | u128::from(map)
}

pub(crate) fn bind_group(ctx: &ReducerContext, group: u64, map: u32, instance: u64) {
    let binds = ctx.db.game_raid_group_bind();
    let id = group_key(group, map);
    binds.id().delete(id);
    binds.insert(RaidGroupBind {
        id,
        group_id: group,
        instance_id: instance,
    });
}

pub(crate) fn group_run(ctx: &ReducerContext, group: u64, map: u32) -> Option<u64> {
    let bind = ctx
        .db
        .game_raid_group_bind()
        .id()
        .find(group_key(group, map))?;
    save_of(ctx, map, bind.instance_id).map(|save| save.instance_id)
}

pub(crate) fn forget_group(ctx: &ReducerContext, group: u64) {
    let binds = ctx.db.game_raid_group_bind();
    for bind in binds.by_group().filter(group).collect::<Vec<_>>() {
        binds.id().delete(bind.id);
    }
}

/// One row per raid map; each firing rewrites its row with the wait to the next notice.
#[table(accessor = game_raid_reset_schedule, scheduled(fire_raid_reset))]
pub struct RaidResetSchedule {
    #[primary_key]
    pub scheduled_id: u64,
    pub scheduled_at: ScheduleAt,
    pub map_id: u32,
    pub reset_at_micros: i64,
    pub notice_micros: i64,
}

/// The first reset after `now` of a map that resets every `reset_days` days, counted from the Unix
/// epoch at the reset hour. vmangos counts from its first start; only the phase differs.
pub(crate) fn next_reset_micros(reset_days: u32, now: i64) -> i64 {
    let period = i64::from(reset_days.max(1)) * DAY_MICROS;
    (now - RESET_HOUR_MICROS).div_euclid(period) * period + period + RESET_HOUR_MICROS
}

/// The reset whose action at `RESET_LEAD_MICROS` before it is still ahead of `now`.
fn upcoming_reset(reset_days: u32, now: i64) -> i64 {
    next_reset_micros(reset_days, now + RESET_LEAD_MICROS)
}

/// vmangos `DungeonResetScheduler::Update`: the first notice still ahead, else the reset itself.
pub(crate) fn next_notice(reset_at: i64, now: i64) -> i64 {
    RESET_NOTICES_SECS
        .iter()
        .map(|secs| reset_at - secs * 1_000_000)
        .find(|due| *due > now)
        .unwrap_or(reset_at - RESET_LEAD_MICROS)
}

pub(crate) fn lapsed(reset_at: i64, now: i64) -> bool {
    now >= reset_at - RESET_LEAD_MICROS
}

/// Whole seconds from `now` to `reset_at`, rounded up, as the client counts them.
pub(crate) fn seconds_left(reset_at: i64, now: i64) -> u32 {
    let micros = reset_at.saturating_sub(now).max(0) as u64;
    u32::try_from(micros.div_ceil(1_000_000)).unwrap_or(u32::MAX)
}

fn now_micros(ctx: &ReducerContext) -> i64 {
    crate::time::now(ctx).to_micros_since_unix_epoch()
}

/// The reset period of a raid map; maps without one never reset, as in vmangos.
fn period_of(map: &GameMap) -> Option<u32> {
    (map.map_type == crate::instance::MAP_TYPE_RAID && map.reset_delay > 0)
        .then_some(map.reset_delay)
}

fn reset_days(ctx: &ReducerContext, map_id: u32) -> Option<u32> {
    ctx.db
        .game_map()
        .id()
        .find(map_id)
        .as_ref()
        .and_then(period_of)
}

fn arm(ctx: &ReducerContext, row: RaidResetSchedule, now: i64) {
    let wait = (row.notice_micros - now).max(1);
    let row = RaidResetSchedule {
        scheduled_at: crate::time::schedule_interval(ctx, TimeDuration::from_micros(wait)),
        ..row
    };
    let schedules = ctx.db.game_raid_reset_schedule();
    if schedules.scheduled_id().find(row.scheduled_id).is_some() {
        schedules.scheduled_id().update(row);
    } else {
        schedules.insert(row);
    }
}

/// The map's next Raid Reset, arming its schedule on this Shard when it has none.
fn ensure_schedule(ctx: &ReducerContext, map_id: u32, reset_days: u32) -> i64 {
    if let Some(row) = ctx
        .db
        .game_raid_reset_schedule()
        .scheduled_id()
        .find(u64::from(map_id))
    {
        return row.reset_at_micros;
    }
    let now = now_micros(ctx);
    let reset_at = upcoming_reset(reset_days, now);
    arm(
        ctx,
        RaidResetSchedule {
            scheduled_id: u64::from(map_id),
            scheduled_at: ScheduleAt::Interval(TimeDuration::from_micros(1)),
            map_id,
            reset_at_micros: reset_at,
            notice_micros: next_notice(reset_at, now),
        },
        now,
    );
    reset_at
}

/// An unsaved raid can also outlive its loaded map. Its reset must be
/// armed even when no boss has yet called PermBindAllPlayers.
pub(crate) fn ensure_raid_reset(ctx: &ReducerContext, map: u32) -> bool {
    let Some(days) = reset_days(ctx, map) else {
        return false;
    };
    ensure_schedule(ctx, map, days);
    true
}

/// Arms the Raid Reset of every imported raid map. The Host counts a stored interval from its
/// beginning again when it opens the Shard, so this also sets each stored wait to what is left of it.
pub(crate) fn arm_reset_schedules(ctx: &ReducerContext) -> u64 {
    let maps: Vec<(u32, u32)> = ctx
        .db
        .game_map()
        .iter()
        .filter_map(|map| Some((map.id, period_of(&map)?)))
        .collect();
    let now = now_micros(ctx);
    let mut armed = 0;
    for (map_id, days) in maps {
        let schedules = ctx.db.game_raid_reset_schedule();
        if let Some(row) = schedules.scheduled_id().find(u64::from(map_id)) {
            arm(ctx, row, now);
        } else {
            ensure_schedule(ctx, map_id, days);
            armed += 1;
        }
    }
    armed
}

#[reducer]
pub fn fire_raid_reset(ctx: &ReducerContext, schedule: RaidResetSchedule) {
    if !crate::time::scheduler_authorized(ctx) {
        return;
    }
    let schedules = ctx.db.game_raid_reset_schedule();
    let Some(mut row) = schedules.scheduled_id().find(schedule.scheduled_id) else {
        return;
    };
    let Some(days) = reset_days(ctx, row.map_id) else {
        schedules.scheduled_id().delete(row.scheduled_id);
        return;
    };
    let now = now_micros(ctx);
    // A firing late past its reset, as after downtime, resets rather than warns.
    if lapsed(row.reset_at_micros, now) {
        reset_map(ctx, row.map_id);
        row.reset_at_micros = upcoming_reset(days, now);
    } else if now >= row.notice_micros {
        warn_map(ctx, row.map_id, seconds_left(row.reset_at_micros, now));
    }
    row.notice_micros = next_notice(row.reset_at_micros, now);
    arm(ctx, row, now);
}

fn warn_map(ctx: &ReducerContext, map_id: u32, seconds: u32) {
    for run in crate::instance::runs_of_map(ctx, map_id) {
        for guid in crate::instance::players_in(ctx, map_id, run) {
            crate::native::instance::raid_reset_warning(ctx, guid, map_id, seconds);
        }
    }
}

/// vmangos `MapPersistentStateManager::_ResetOrWarnAll` without a warning.
fn reset_map(ctx: &ReducerContext, map_id: u32) {
    let lockouts = ctx.db.game_raid_lockout();
    for lockout in lockouts.by_map().filter(&map_id).collect::<Vec<_>>() {
        lockouts.id().delete(lockout.id);
    }
    let saves = ctx.db.game_instance_save();
    for save in saves.by_map().filter(&map_id).collect::<Vec<_>>() {
        forget_run(ctx, save.instance_id);
    }
    crate::instance::reset_runs_of_map(ctx, map_id);
    log::info!("Raid Reset of map {map_id}");
}

/// vmangos `Map::BindToInstanceOrRaid` for a creature that a player, its pet or its tap killed.
pub(crate) fn creature_died(
    ctx: &ReducerContext,
    victim: &WorldEntity,
    killer: Option<u64>,
    tappers: &[u64],
) {
    if victim.instance_id == 0 {
        return;
    }
    let Some(days) = reset_days(ctx, victim.map_id) else {
        return;
    };
    if !ctx
        .db
        .game_creature_template()
        .entry()
        .find(victim.entry)
        .is_some_and(|template| template.traits & creature_traits::LOCKS_RAID != 0)
    {
        return;
    }
    let player = killer.and_then(|killer| {
        if killer == victim.guid {
            return tappers.first().copied();
        }
        let entities = ctx.db.game_world_entity();
        let unit = entities.guid().find(killer)?;
        if unit.is_player() {
            return Some(killer);
        }
        entities
            .guid()
            .find(unit.owner_guid)
            .filter(|owner| owner.is_player())
            .map(|owner| owner.guid)
    });
    if let Some(player) = player {
        save_run(ctx, victim.map_id, victim.instance_id, days, player);
    }
}

/// DungeonMap::PermBindAllPlayers binds the killer's Group only if its leader is inside.
fn save_run(ctx: &ReducerContext, map_id: u32, instance_id: u64, reset_days: u32, player: u64) {
    // PermBindAllPlayers sends anyone still inside a resetting raid home.
    // A late kill must never recreate the save that the reset just removed.
    if !crate::instance::run_is_live(ctx, instance_id, map_id) {
        for guid in crate::instance::players_in(ctx, map_id, instance_id) {
            if let Err(refusal) = crate::character::recall_to_home(ctx, guid) {
                log::warn!("Cannot send {guid} home from resetting raid {instance_id}: {refusal}");
            }
        }
        return;
    }
    let reset_at = save_deadline(ctx, map_id, instance_id, reset_days);
    use crate::game_group;
    let inside = crate::instance::players_in(ctx, map_id, instance_id);
    if let Some(group) = crate::group::group_of(ctx, player)
        .and_then(|member| ctx.db.game_group().group_id().find(member.group_id))
        .filter(|group| inside.contains(&group.leader_guid))
    {
        bind_group(ctx, group.group_id, map_id, instance_id);
    }
    for guid in inside {
        lock(ctx, guid, map_id, instance_id, reset_at);
    }
}

/// BindToInstanceOrRaid can bind a single quest accepter before the next boss kill.
pub(crate) fn bind_player(ctx: &ReducerContext, guid: u64, map_id: u32, instance_id: u64) {
    if let Some(days) = reset_days(ctx, map_id) {
        let reset_at = save_deadline(ctx, map_id, instance_id, days);
        lock(ctx, guid, map_id, instance_id, reset_at);
    }
}

fn save_deadline(ctx: &ReducerContext, map_id: u32, instance_id: u64, reset_days: u32) -> i64 {
    let reset_at = ensure_schedule(ctx, map_id, reset_days);
    let save = InstanceSave {
        instance_id,
        map_id,
        reset_at_micros: reset_at,
    };
    let saves = ctx.db.game_instance_save();
    match saves.instance_id().find(instance_id) {
        Some(held) if held.reset_at_micros == reset_at => {}
        Some(_) => {
            saves.instance_id().update(save);
        }
        None => {
            saves.insert(save);
        }
    }
    reset_at
}

/// A Character keeps a lockout until its reset, as vmangos binds only `if (!bind || !bind->perm)`:
/// a lockout to another run of the map stays, and a lapsed one gives way.
fn lock(ctx: &ReducerContext, guid: u64, map_id: u32, instance_id: u64, reset_at: i64) {
    let now = now_micros(ctx);
    let lockouts = ctx.db.game_raid_lockout();
    let held: Vec<RaidLockout> = lockouts
        .by_character()
        .filter(&guid)
        .filter(|lockout| lockout.map_id == map_id)
        .collect();
    if let Some(existing) = held
        .iter()
        .find(|lockout| !lapsed(lockout.reset_at_micros, now))
    {
        if existing.instance_id == instance_id && host(ctx, existing) == ctx.database_identity() {
            remember_member(ctx, guid, map_id, instance_id);
        }
        return;
    }
    for lockout in held {
        lockouts.id().delete(lockout.id);
    }
    remember_member(ctx, guid, map_id, instance_id);
    lockouts.insert(RaidLockout {
        id: 0,
        character_guid: guid,
        map_id,
        instance_id,
        reset_at_micros: reset_at,
        world: Some(ctx.database_identity()),
    });
    crate::native::instance::instance_save_created(ctx, guid);
}

/// The unlapsed save of a run on this Shard: one primary-key read.
pub(crate) fn save_of(ctx: &ReducerContext, map_id: u32, instance_id: u64) -> Option<InstanceSave> {
    ctx.db
        .game_instance_save()
        .instance_id()
        .find(instance_id)
        .filter(|save| save.map_id == map_id && !lapsed(save.reset_at_micros, now_micros(ctx)))
}

/// DungeonMap::BindPlayerOrGroupOnEnter propagates only a permanent Group bind.
pub(crate) fn lock_on_entry(ctx: &ReducerContext, guid: u64, map_id: u32, instance_id: u64) {
    let Some(save) = save_of(ctx, map_id, instance_id) else {
        return;
    };
    if destination(ctx, guid, map_id) == Some((instance_id, ctx.database_identity())) {
        // Backfill a lockout that predates host-side membership, including
        // a solo return without a permanent Group bind.
        remember_member(ctx, guid, map_id, instance_id);
    } else if crate::group::group_of(ctx, guid)
        .is_some_and(|member| group_run(ctx, member.group_id, map_id) == Some(instance_id))
    {
        lock(ctx, guid, map_id, instance_id, save.reset_at_micros);
    }
}

/// vmangos `MapManager::CreateInstance` takes the Character's own permanent bind before the run
/// it was sent to, so a summon or a teleport into another run of the map lands in the locked run.
/// The host is part of the destination even when two hosts allocated the same id.
pub(crate) fn own_run(
    ctx: &ReducerContext,
    guid: u64,
    map_id: u32,
    instance_id: u64,
) -> Result<u64, crate::actor::ActionRefusal> {
    if instance_id == 0 {
        return Ok(0);
    }
    let Some((locked, world)) = destination(ctx, guid, map_id) else {
        return Ok(instance_id);
    };
    if world != ctx.database_identity() {
        return Ok(locked);
    }
    if crate::instance::restore_saved_run(ctx, map_id, locked) {
        return Ok(locked);
    }
    Err(crate::actor::ActionRefusal::new(
        crate::actor::ActionRefusalKind::CannotAct,
        "the Character's Raid Lockout names a run that is gone",
    ))
}

fn active_lockouts(ctx: &ReducerContext, guid: u64) -> impl Iterator<Item = RaidLockout> + '_ {
    let now = now_micros(ctx);
    ctx.db
        .game_raid_lockout()
        .by_character()
        .filter(guid)
        .filter(move |lockout| !lapsed(lockout.reset_at_micros, now))
}

// The default map owner hosted lockouts made before host identities were stored.
fn host(ctx: &ReducerContext, row: &RaidLockout) -> Identity {
    use crate::native::directory::game_map_owner;
    row.world
        .or_else(|| {
            ctx.db
                .game_map_owner()
                .map_id()
                .find(row.map_id)
                .map(|owner| owner.world)
        })
        .unwrap_or(ctx.database_identity())
}

pub(crate) fn destination(ctx: &ReducerContext, guid: u64, map: u32) -> Option<(u64, Identity)> {
    active_lockouts(ctx, guid)
        .find(|row| row.map_id == map)
        .map(|row| (row.instance_id, host(ctx, &row)))
}

pub(crate) fn locked_run(ctx: &ReducerContext, guid: u64, map_id: u32) -> Option<u64> {
    destination(ctx, guid, map_id).map(|(id, _)| id)
}

/// Each map and run that the Character's unlapsed Raid Lockouts name.
pub(crate) fn locked_runs(ctx: &ReducerContext, guid: u64) -> Vec<(u32, u64)> {
    active_lockouts(ctx, guid)
        .map(|row| (row.map_id, row.instance_id))
        .collect()
}

pub(crate) fn holds_lockout(ctx: &ReducerContext, guid: u64, instance_id: u64) -> bool {
    active_lockouts(ctx, guid)
        .any(|row| row.instance_id == instance_id && host(ctx, &row) == ctx.database_identity())
}

/// True while a boss kill saved the run and its map's Raid Reset has not come.
pub(crate) fn keeps_run(ctx: &ReducerContext, instance_id: u64) -> bool {
    ctx.db
        .game_instance_save()
        .instance_id()
        .find(instance_id)
        .is_some_and(|save| !lapsed(save.reset_at_micros, now_micros(ctx)))
}

pub(crate) fn forget_run(ctx: &ReducerContext, instance_id: u64) {
    ctx.db
        .game_raid_save_member()
        .by_instance()
        .delete(instance_id);
    let binds = ctx.db.game_raid_group_bind();
    for bind in binds.by_instance().filter(instance_id).collect::<Vec<_>>() {
        binds.id().delete(bind.id);
    }
    ctx.db
        .game_instance_save()
        .instance_id()
        .delete(instance_id);
}

/// vmangos `Player::SendRaidInfo`: each Raid Lockout as its map, seconds to its reset and run.
pub(crate) fn raid_info(ctx: &ReducerContext, guid: u64) -> Vec<(u32, u32, u64)> {
    let now = now_micros(ctx);
    let mut rows: Vec<(u32, u32, u64)> = ctx
        .db
        .game_raid_lockout()
        .by_character()
        .filter(&guid)
        .filter(|lockout| !lapsed(lockout.reset_at_micros, now))
        .map(|lockout| {
            (
                lockout.map_id,
                seconds_left(lockout.reset_at_micros, now),
                lockout.instance_id,
            )
        })
        .collect();
    rows.sort_unstable();
    rows
}

/// Seconds to the map's next Raid Reset, for a raid map that resets.
pub(crate) fn seconds_to_reset(ctx: &ReducerContext, map_id: u32) -> Option<u32> {
    let days = reset_days(ctx, map_id)?;
    let now = now_micros(ctx);
    let reset_at = ctx
        .db
        .game_raid_reset_schedule()
        .scheduled_id()
        .find(u64::from(map_id))
        .map_or_else(|| upcoming_reset(days, now), |row| row.reset_at_micros);
    Some(seconds_left(reset_at, now))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_remote_leader_keeps_only_the_hosts_unexpired_saves() {
        let on_host = [(533, 17), (409, 22)];
        let travelling = Vec::new();
        let runs = member_runs(on_host.into_iter().chain(travelling), |map, id| {
            (map, id) == (533, 17)
        });
        assert_eq!(runs, [(533, 17)]);
    }

    const SECOND: i64 = 1_000_000;
    /// Thursday 2027-07-01 04:00 UTC, day 21,000 of the Unix epoch.
    const THURSDAY_RESET: i64 = (21_000 * 86_400 + 4 * 3_600) * SECOND;

    #[test]
    fn a_seven_day_raid_resets_on_thursdays_at_four_utc() {
        assert_eq!(
            next_reset_micros(7, THURSDAY_RESET - SECOND),
            THURSDAY_RESET
        );
        assert_eq!(
            next_reset_micros(7, THURSDAY_RESET),
            THURSDAY_RESET + 7 * 86_400 * SECOND
        );
    }

    #[test]
    fn a_three_day_raid_resets_every_third_day_at_four_utc() {
        let reset = (21_000 * 86_400 + 4 * 3_600) * SECOND;
        assert_eq!(next_reset_micros(3, reset - SECOND), reset);
        assert_eq!(next_reset_micros(3, reset), reset + 3 * 86_400 * SECOND);
    }

    #[test]
    fn notices_come_an_hour_fifteen_and_five_minutes_before_and_the_reset_a_minute_before() {
        let notices: Vec<i64> = [
            THURSDAY_RESET - 7_200 * SECOND,
            THURSDAY_RESET - 3_600 * SECOND,
            THURSDAY_RESET - 900 * SECOND,
            THURSDAY_RESET - 300 * SECOND,
        ]
        .iter()
        .map(|now| (THURSDAY_RESET - next_notice(THURSDAY_RESET, *now)) / SECOND)
        .collect();
        assert_eq!(notices, [3_600, 900, 300, 60]);
        assert_eq!(
            next_notice(THURSDAY_RESET, THURSDAY_RESET),
            THURSDAY_RESET - 60 * SECOND,
            "a missed reset runs at once"
        );
    }

    #[test]
    fn a_lockout_lapses_at_the_reset_action_a_minute_before_its_shown_time() {
        assert!(!lapsed(THURSDAY_RESET, THURSDAY_RESET - 61 * SECOND));
        assert!(lapsed(THURSDAY_RESET, THURSDAY_RESET - 60 * SECOND));
    }

    #[test]
    fn the_reset_after_an_action_is_the_next_period() {
        assert_eq!(
            upcoming_reset(7, THURSDAY_RESET - 60 * SECOND),
            THURSDAY_RESET + 7 * 86_400 * SECOND
        );
        assert_eq!(
            upcoming_reset(7, THURSDAY_RESET - 61 * SECOND),
            THURSDAY_RESET
        );
    }

    #[test]
    fn seconds_left_round_up_and_stop_at_zero() {
        assert_eq!(seconds_left(10 * SECOND, 0), 10);
        assert_eq!(seconds_left(10 * SECOND, 1), 10);
        assert_eq!(seconds_left(10 * SECOND, 10 * SECOND), 0);
        assert_eq!(seconds_left(0, 10 * SECOND), 0);
        assert_eq!(seconds_left(i64::MAX, i64::MIN), u32::MAX);
    }
}
