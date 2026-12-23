use spacetimedb::sats::bsatn;
use spacetimedb::{
    reducer, table, Identity, ReducerContext, ScheduleAt, SpacetimeType, Table, TimeDuration,
};

use super::peer_call::report::ReportKey;
use super::realm_shard::{game_native_away, NativeAway};
use crate::game_character;
use crate::peer::{is_peer, realm_shard, role, world_shard, ShardRole};
use crate::remote_bindings::peer as remote;

#[table(accessor = game_map_owner)]
pub struct MapOwner {
    #[primary_key]
    pub map_id: u32,
    pub world: Identity,
}

#[table(accessor = game_character_start_map)]
pub struct CharacterStartMap {
    #[primary_key]
    pub race_class: u16,
    pub map_id: u32,
}

#[table(
    accessor = game_character_directory,
    index(accessor = by_account, btree(columns = [account_id])),
    index(accessor = replay_order, btree(columns = [guid, account_id]))
)]
pub struct CharacterDirectory {
    #[primary_key]
    pub guid: u64,
    pub account_id: u64,
    pub world: Identity,
}

#[table(accessor = game_character_directory_version)]
pub struct CharacterDirectoryVersion {
    #[primary_key]
    pub guid: u64,
    pub revision: u64,
    pub world: Identity,
}

#[reducer]
pub fn operator_set_map_owner(
    ctx: &ReducerContext,
    map_id: u32,
    world: Identity,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    match role(ctx) {
        Some(ShardRole::Realm { .. }) if is_peer(ctx, world) => {}
        Some(ShardRole::World { .. })
            if world == ctx.database_identity() || is_peer(ctx, world) => {}
        _ => return Err("map owner must be a World Shard of this Realm".into()),
    }
    let owners = ctx.db.game_map_owner();
    if owners
        .map_id()
        .find(map_id)
        .is_some_and(|owner| owner.world != world)
    {
        return Err("moving a map requires a Character Transfer".into());
    }
    let new_world = world_shard(ctx).is_some() && !worlds(ctx).contains(&world);
    owners.map_id().delete(map_id);
    owners.insert(MapOwner { map_id, world });
    if new_world {
        super::realm_report::report_everything(ctx, world);
    }
    if realm_shard(ctx).is_some() {
        report_characters(ctx);
    }
    Ok(())
}

#[reducer]
pub fn operator_set_character_start_map(
    ctx: &ReducerContext,
    race: u8,
    class: u8,
    map_id: u32,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    if world_shard(ctx).is_none() || ctx.db.game_map_owner().map_id().find(map_id).is_none() {
        return Err("start map requires a Realm Shard map owner".into());
    }
    let race_class = lyracore_package_delta::packed_race_class_id(race, class) as u16;
    ctx.db
        .game_character_start_map()
        .race_class()
        .delete(race_class);
    ctx.db
        .game_character_start_map()
        .insert(CharacterStartMap { race_class, map_id });
    Ok(())
}

pub(super) fn require_world(ctx: &ReducerContext) -> Result<(), String> {
    let sender = ctx.sender();
    let configured = world_shard(ctx).is_some_and(|default| {
        default == sender
            || super::instance_allocation::worlds(ctx).any(|world| world == sender)
            || ctx
                .db
                .game_map_owner()
                .iter()
                .any(|owner| owner.world == sender)
    });
    crate::peer::require_sender(ctx, configured.then_some(sender))
}

pub(crate) fn owns_map(ctx: &ReducerContext, map_id: u32) -> bool {
    super::instance_allocation::hosts(ctx, map_id, ctx.database_identity())
        || realm_shard(ctx).is_none()
        || ctx.db.game_map_owner().iter().next().is_none()
}

pub(crate) fn transfer_target(ctx: &ReducerContext, map_id: u32) -> Option<Identity> {
    let realm = realm_shard(ctx)?;
    ctx.db
        .game_map_owner()
        .map_id()
        .find(map_id)
        .map(|owner| owner.world)
        .filter(|world| {
            *world != ctx.database_identity() && *world != realm && is_peer(ctx, *world)
        })
}

pub(crate) fn transfer_destination(
    ctx: &ReducerContext,
    guid: u64,
    map: u32,
    instance: u64,
) -> Option<Identity> {
    use crate::instance::game_instance_binding;
    if crate::instance::is_dungeon_map(map) && instance != 0 {
        if let Some((saved, host)) = crate::raid_lockout::destination(ctx, guid, map) {
            if saved == instance {
                return (host != ctx.database_identity()).then_some(host);
            }
        }
        if let Some(world) = ctx
            .db
            .game_instance_binding()
            .by_character()
            .filter(guid)
            .find(|binding| binding.map_id == map && binding.instance_id == instance)
            .and_then(|binding| binding.world)
        {
            return realm_shard(ctx)
                .filter(|realm| world != *realm && world != ctx.database_identity())
                .map(|_| world);
        }
    }
    let realm = realm_shard(ctx)?;
    ctx.db
        .game_map_owner()
        .map_id()
        .find(map)
        .map(|owner| owner.world)
        .filter(|world| *world != ctx.database_identity() && *world != realm)
}

pub(crate) fn worlds(ctx: &ReducerContext) -> std::collections::BTreeSet<Identity> {
    world_shard(ctx)
        .into_iter()
        .chain(ctx.db.game_map_owner().iter().map(|owner| owner.world))
        .chain(super::instance_allocation::worlds(ctx))
        .collect()
}

pub(super) fn character_world(
    ctx: &ReducerContext,
    account_id: u64,
    guid: u64,
) -> Option<Identity> {
    let explicit = ctx.db.game_map_owner().iter().next().is_some();
    route_character(
        ctx.db
            .game_character_directory()
            .guid()
            .find(guid)
            .map(|entry| (entry.account_id, entry.world)),
        account_id,
        world_shard(ctx),
        explicit,
    )
}

/// The World Shard of the World Session a request claims, while it is still current.
pub(super) fn current_world(
    ctx: &ReducerContext,
    account_id: u64,
    guid: u64,
    connection: u128,
) -> Option<Identity> {
    session_world(
        account_id,
        guid,
        connection,
        ctx.db.game_character_directory().guid().find(guid).as_ref(),
        ctx.db
            .game_native_away()
            .account_id()
            .find(account_id)
            .as_ref(),
    )
}

fn session_world(
    account_id: u64,
    guid: u64,
    connection: u128,
    entry: Option<&CharacterDirectory>,
    away: Option<&NativeAway>,
) -> Option<Identity> {
    let (entry, away) = (entry?, away?);
    (entry.account_id == account_id
        && away.character_guid == guid
        && away.connection_id.to_u128() == connection
        && away.world == Some(entry.world))
    .then_some(entry.world)
}

fn route_character(
    entry: Option<(u64, Identity)>,
    account_id: u64,
    default: Option<Identity>,
    explicit: bool,
) -> Option<Identity> {
    match entry {
        Some((owner, world)) => (owner == account_id).then_some(world),
        None => default.filter(|_| !explicit),
    }
}

pub(super) fn create_world(ctx: &ReducerContext, race: u8, class: u8) -> Option<Identity> {
    if ctx.db.game_map_owner().iter().next().is_none() {
        return world_shard(ctx);
    }
    let key = lyracore_package_delta::packed_race_class_id(race, class) as u16;
    let start = ctx.db.game_character_start_map().race_class().find(key)?;
    ctx.db
        .game_map_owner()
        .map_id()
        .find(start.map_id)
        .map(|owner| owner.world)
}

#[table(accessor = game_directory_clock)]
pub struct DirectoryClock {
    #[primary_key]
    pub id: u8,
    pub revision: u64,
}

pub(super) fn observe_revision(ctx: &ReducerContext, revision: u64) {
    let clock = ctx.db.game_directory_clock();
    let revision = revision.max(clock.id().find(0).map_or(0, |row| row.revision));
    clock.id().delete(0);
    clock.insert(DirectoryClock { id: 0, revision });
}

/// The last revision this Realm Shard issued or observed; every later one is greater.
pub(super) fn latest_revision(ctx: &ReducerContext) -> u64 {
    ctx.db
        .game_directory_clock()
        .id()
        .find(0)
        .map_or(0, |row| row.revision)
}

pub(super) fn revision(ctx: &ReducerContext) -> u64 {
    let revision = (ctx.timestamp.to_micros_since_unix_epoch() as u64).max(
        ctx.db
            .game_directory_clock()
            .id()
            .find(0)
            .map_or(0, |row| row.revision + 1),
    );
    observe_revision(ctx, revision);
    revision
}

pub(crate) fn changed(ctx: &ReducerContext, account_id: u64, guid: u64, present: bool) {
    if !present {
        super::chat::forget_whispers(ctx, guid);
    }
    send_changes(ctx, account_id, vec![(guid, present)]);
}

fn send_changes(ctx: &ReducerContext, account_id: u64, changes: Vec<(u64, bool)>) {
    let Some(realm) = realm_shard(ctx) else {
        return;
    };
    let revision = revision(ctx);
    let profiles: Vec<_> = changes
        .into_iter()
        .filter_map(|(guid, present)| {
            let character = if present {
                Some(crate::helpers::character_by_guid(ctx, guid)?)
            } else {
                None
            };
            Some(CharacterProfile {
                guid,
                account_id,
                world: ctx.database_identity(),
                revision,
                name: character
                    .as_ref()
                    .map_or_else(String::new, |character| character.name.clone()),
                race: character.as_ref().map_or(0, |character| character.race),
                class: character.as_ref().map_or(0, |character| character.class),
                gender: character.as_ref().map_or(0, |character| character.gender),
                deleted: !present,
            })
        })
        .collect();
    if profiles.is_empty() {
        return;
    }
    for profile in profiles.iter().filter(|profile| profile.deleted) {
        keep_tombstone(ctx, profile);
    }
    let report = ProfileReport {
        profiles,
        snapshot: None,
    };
    super::peer_call::send(ctx, realm, &report);
}

/// A deletion a World Shard reported that its Realm Shard has not accepted yet. A full report of
/// its Characters carries it again, so no lost or abandoned call loses a deletion.
#[table(accessor = game_unconfirmed_deletion)]
pub struct UnconfirmedDeletion {
    #[primary_key]
    pub guid: u64,
    pub account_id: u64,
    pub revision: u64,
}

fn keep_tombstone(ctx: &ReducerContext, profile: &CharacterProfile) {
    let deletions = ctx.db.game_unconfirmed_deletion();
    deletions.guid().delete(profile.guid);
    deletions.insert(UnconfirmedDeletion {
        guid: profile.guid,
        account_id: profile.account_id,
        revision: profile.revision,
    });
}

/// Forgets the deletions of `report`, which the Realm Shard accepted, unless a later one was kept.
fn confirm_tombstones(ctx: &ReducerContext, report: &ProfileReport) {
    let deletions = ctx.db.game_unconfirmed_deletion();
    for profile in report.profiles.iter().filter(|profile| profile.deleted) {
        if deletions
            .guid()
            .find(profile.guid)
            .is_some_and(|kept| kept.revision <= profile.revision)
        {
            deletions.guid().delete(profile.guid);
        }
    }
}

pub(crate) fn report_characters(ctx: &ReducerContext) {
    let Some(realm) = realm_shard(ctx) else {
        return;
    };
    super::ticket::queue::attach(ctx);
    let revision = revision(ctx);
    let mut complete = true;
    let mut profiles = Vec::new();
    for character in ctx.db.game_character().iter() {
        if crate::transfer::is_in_transit(ctx, character.guid) {
            complete = false;
            continue;
        }
        profiles.push(CharacterProfile {
            guid: character.guid,
            account_id: character.account_id,
            world: ctx.database_identity(),
            revision,
            name: character.name,
            race: character.race,
            class: character.class,
            gender: character.gender,
            deleted: false,
        });
    }
    profiles.extend(
        ctx.db
            .game_unconfirmed_deletion()
            .iter()
            .map(|deletion| CharacterProfile {
                guid: deletion.guid,
                account_id: deletion.account_id,
                world: ctx.database_identity(),
                revision: deletion.revision,
                name: String::new(),
                race: 0,
                class: 0,
                gender: 0,
                deleted: true,
            }),
    );
    let total = profiles.len().div_ceil(128).max(1);
    for index in 0..total {
        let start = index * 128;
        let report = ProfileReport {
            profiles: profiles[start..profiles.len().min(start + 128)].to_vec(),
            snapshot: complete.then_some(super::character_names::NameReport {
                revision,
                index: index as u32,
                total: total as u32,
            }),
        };
        super::peer_call::send(ctx, realm, &report);
    }
}

pub(super) fn apply(
    ctx: &ReducerContext,
    account_id: u64,
    changes: &[u8],
    revision: u64,
) -> Result<(), String> {
    let changes: Vec<(u64, bool)> =
        bsatn::from_slice(changes).map_err(|error| error.to_string())?;
    for (guid, present) in changes {
        let versions = ctx.db.game_character_directory_version();
        if let Some(version) = versions.guid().find(guid) {
            if version.revision >= revision {
                continue;
            }
            if version.world != ctx.sender() {
                return Err("Character directory owner cannot change without a Transfer".into());
            }
        }
        let directory = ctx.db.game_character_directory();
        if directory
            .guid()
            .find(guid)
            .is_some_and(|entry| entry.account_id != account_id)
        {
            return Err("Character directory Account cannot change".into());
        }
        versions.guid().delete(guid);
        versions.insert(CharacterDirectoryVersion {
            guid,
            revision,
            world: ctx.sender(),
        });
        if !present {
            super::chat::forget_whispers(ctx, guid);
            super::character_names::deleted(ctx, guid);
            super::instance_allocation::forget(ctx, guid, false);
            super::realm_party::deleted(ctx, guid)?;
            super::realm_guild::deleted(ctx, guid);
        }
        directory.guid().delete(guid);
        if present {
            directory.insert(CharacterDirectory {
                guid,
                account_id,
                world: ctx.sender(),
            });
        }
    }
    Ok(())
}

#[table(
    accessor = game_character_profile,
    index(accessor = replay_order, btree(columns = [guid, revision]))
)]
#[derive(Clone)]
pub struct CharacterProfile {
    #[primary_key]
    pub guid: u64,
    pub account_id: u64,
    pub world: Identity,
    pub revision: u64,
    pub name: String,
    pub race: u8,
    pub class: u8,
    pub gender: u8,
    pub deleted: bool,
}

/// A World Shard's Character profile changes, with the name report's completeness marker when the
/// report is part of a full report of its Characters.
#[derive(SpacetimeType)]
pub struct ProfileReport {
    profiles: Vec<CharacterProfile>,
    snapshot: Option<super::character_names::NameReport>,
}

impl ProfileReport {
    /// Profiles that are not part of a full report.
    pub(super) fn changes(profiles: Vec<CharacterProfile>) -> Self {
        Self {
            profiles,
            snapshot: None,
        }
    }
}

impl super::peer_call::Call for ProfileReport {
    const KIND: super::peer_call::CallKind = super::peer_call::CallKind::CharacterProfiles;

    fn subject(&self) -> String {
        let deleted: Vec<_> = (self.profiles.iter())
            .filter(|profile| profile.deleted)
            .map(|profile| profile.guid)
            .collect();
        match deleted.as_slice() {
            [] => format!("{} Character profiles", self.profiles.len()),
            deleted => format!(
                "{} Character profiles, deleting {deleted:?}",
                self.profiles.len()
            ),
        }
    }
}

/// Refuses a caller that is not one of this Realm Shard's World Shards.
pub(super) fn apply_profiles(ctx: &ReducerContext, report: ProfileReport) -> Result<(), String> {
    require_world(ctx)?;
    store_reported(ctx, report, true)
}

// A refused or undelivered call resends until it lands. An abandoned one settles: its deletions
// stay in `game_unconfirmed_deletion`, and the next full report carries them.
pub(super) fn answered(
    ctx: &ReducerContext,
    target: Identity,
    report: ProfileReport,
    outcome: super::peer_call::Outcome,
) -> super::peer_call::Answer {
    use super::peer_call::{Answer, Outcome};
    match outcome {
        Outcome::Accepted => {
            confirm_tombstones(ctx, &report);
            Answer::Settled
        }
        Outcome::Refused(_) | Outcome::Undelivered(_) => Answer::Resend,
        Outcome::Abandoned(abandonment) => {
            spacetimedb::log::warn!(
                "{} to {target} dropped ({}); operator_report_character_profiles reports the \
                 World Shard's Characters and unconfirmed deletions again",
                super::peer_call::Call::subject(&report),
                abandonment.reason("abandoned")
            );
            Answer::Settled
        }
    }
}

#[table(accessor = game_character_profiles, outbox(remote::idc_character_profiles))]
pub struct CharacterProfiles {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    #[target]
    pub database: remote::Identity,
    pub profiles: Vec<u8>,
}

#[table(accessor = game_character_profiles_retry, scheduled(retry_character_profiles))]
pub struct CharacterProfilesRetry {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub scheduled_at: ScheduleAt,
    pub call: CharacterProfiles,
}

crate::outside_table_catalog!(
    game_unconfirmed_deletion,
    game_map_owner,
    game_character_start_map,
    game_character_directory,
    game_character_directory_version,
    game_directory_clock,
    game_character_profile,
    game_character_profiles,
    game_character_profiles_retry
);
crate::virtual_clock_exempt!(game_character_profiles_retry);

fn require_profile_sender(ctx: &ReducerContext) -> Result<bool, String> {
    let realm = world_shard(ctx).is_some();
    if realm {
        require_world(ctx)?;
    } else {
        crate::peer::require_sender(ctx, realm_shard(ctx))?;
    }
    Ok(realm)
}

#[reducer]
pub fn idc_character_profiles(ctx: &ReducerContext, profiles: Vec<u8>) -> Result<(), String> {
    let realm = require_profile_sender(ctx)?;
    let report: ProfileReport = bsatn::from_slice(&profiles)
        .or_else(|_| {
            bsatn::from_slice::<Vec<CharacterProfile>>(&profiles).map(|profiles| ProfileReport {
                profiles,
                snapshot: None,
            })
        })
        .map_err(|error| error.to_string())?;
    store_reported(ctx, report, realm)
}

/// Stores the newer profiles of `report`. On the Realm Shard (`realm`), they also change the
/// Character directory and Character names, and go on to the World Shards.
fn store_reported(ctx: &ReducerContext, report: ProfileReport, realm: bool) -> Result<(), String> {
    let mut accepted = Vec::new();
    for profile in report.profiles {
        if realm {
            if profile.world != ctx.sender() {
                return Err("Character profile source differs from its World Shard".into());
            }
            if let Some(version) = ctx
                .db
                .game_character_directory_version()
                .guid()
                .find(profile.guid)
                .filter(|version| version.revision >= profile.revision)
            {
                let current = ctx.db.game_character_directory().guid().find(profile.guid);
                let same_owner = version.world == ctx.sender()
                    && match current {
                        Some(entry) => {
                            !profile.deleted
                                && entry.world == ctx.sender()
                                && entry.account_id == profile.account_id
                        }
                        None => profile.deleted,
                    };
                if !same_owner {
                    continue;
                }
            } else {
                let changes = bsatn::to_vec(&vec![(profile.guid, !profile.deleted)])
                    .expect("directory change encodes");
                apply(ctx, profile.account_id, &changes, profile.revision)?;
            }
        }
        let table = ctx.db.game_character_profile();
        if table
            .guid()
            .find(profile.guid)
            .is_some_and(|old| old.revision >= profile.revision)
        {
            continue;
        }
        observe_revision(ctx, profile.revision);
        if realm {
            super::character_names::observe(ctx, &profile)?;
        }
        if !realm && profile.deleted {
            deleted_elsewhere(ctx, profile.guid);
        }
        table.guid().delete(profile.guid);
        table.insert(profile.clone());
        accepted.push(profile);
    }
    if realm {
        publish_profiles(ctx, &accepted);
        if let Some(snapshot) = report.snapshot {
            super::character_names::reported(ctx, snapshot)?;
        }
    }
    Ok(())
}

fn publish_profiles(ctx: &ReducerContext, profiles: &[CharacterProfile]) {
    let keys: Vec<_> = (profiles.iter())
        .map(|profile| ReportKey::Profile(profile.guid))
        .collect();
    super::realm_report::changed(ctx, &keys);
}

pub(super) fn reported_profiles(ctx: &ReducerContext, guids: &[u64]) -> Vec<CharacterProfile> {
    let profiles = ctx.db.game_character_profile();
    guids
        .iter()
        .filter_map(|guid| profiles.guid().find(guid))
        .collect()
}

/// Stores the Realm Shard's newer profiles on a World Shard.
pub(super) fn project_profiles(ctx: &ReducerContext, profiles: Vec<CharacterProfile>) {
    let table = ctx.db.game_character_profile();
    for profile in profiles {
        if let Some(old) = table.guid().find(profile.guid) {
            if old.revision >= profile.revision {
                continue;
            }
            if !profile.deleted && !old.deleted && old.name != profile.name {
                super::invalidate_player_name(ctx, profile.guid);
            }
        }
        observe_revision(ctx, profile.revision);
        if profile.deleted {
            deleted_elsewhere(ctx, profile.guid);
        }
        table.guid().delete(profile.guid);
        table.insert(profile);
    }
}

fn deleted_elsewhere(ctx: &ReducerContext, guid: u64) {
    super::social::deleted(ctx, guid);
    super::realm_party::forget_deleted(ctx, guid);
    crate::battleground::queue::forget_character(ctx, guid);
}

#[reducer(on_result(game_character_profiles))]
pub fn character_profiles_answered(
    ctx: &ReducerContext,
    call: CharacterProfiles,
    result: Result<(), String>,
) -> Result<(), String> {
    crate::peer::require_host_result(ctx)?;
    character_profiles_result(ctx, call, result);
    Ok(())
}

fn character_profiles_result(
    ctx: &ReducerContext,
    call: CharacterProfiles,
    result: Result<(), String>,
) {
    if let Err(error) = result {
        spacetimedb::log::warn!("Character profiles to {} wait: {error}", call.database.0);
        ctx.db
            .game_character_profiles_retry()
            .insert(CharacterProfilesRetry {
                id: 0,
                scheduled_at: (ctx.timestamp + TimeDuration::from_micros(1_000_000)).into(),
                call,
            });
    }
}

#[reducer]
pub fn retry_character_profiles(ctx: &ReducerContext, retry: CharacterProfilesRetry) {
    if crate::time::scheduler_authorized(ctx) && is_peer(ctx, retry.call.database.0) {
        let row = CharacterProfiles {
            id: 0,
            ..retry.call
        };
        if let Err(too_large) = crate::peer::queue(ctx.db.game_character_profiles(), row) {
            spacetimedb::log::error!("Character profiles not resent: {too_large}");
        }
    }
}

/// Gives up a resend from `game_character_profiles_retry`, queued before profile changes were Peer
/// Calls, that will never land. Its deletions go to `game_unconfirmed_deletion`, so the next full
/// report, `operator_report_character_profiles` on this World Shard, carries them. Only a World
/// Shard's resend to its Realm Shard may be given up: only that full report sends them again.
#[reducer]
pub fn operator_abandon_profiles_retry(ctx: &ReducerContext, retry_id: u64) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let retries = ctx.db.game_character_profiles_retry();
    let retry = retries
        .id()
        .find(retry_id)
        .ok_or("no profile resend waits with this id")?;
    if realm_shard(ctx) != Some(retry.call.database.0) {
        return Err(
            "only a World Shard's profile resend to its Realm Shard can be abandoned".into(),
        );
    }
    let bytes = &retry.call.profiles;
    let profiles = bsatn::from_slice::<ProfileReport>(bytes)
        .map(|report| report.profiles)
        .or_else(|_| bsatn::from_slice::<Vec<CharacterProfile>>(bytes))
        .map_err(|error| format!("the resend cannot be read: {error}"))?;
    for profile in profiles.iter().filter(|profile| profile.deleted) {
        keep_tombstone(ctx, profile);
    }
    retries.id().delete(retry_id);
    Ok(())
}

#[reducer]
pub fn operator_report_character_profiles(ctx: &ReducerContext) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    if world_shard(ctx).is_some() {
        let keys: Vec<_> = (ctx.db.game_character_profile().iter())
            .map(|profile| ReportKey::Profile(profile.guid))
            .collect();
        super::realm_report::changed_afresh(ctx, &keys);
    } else if realm_shard(ctx).is_some() {
        report_characters(ctx);
    } else {
        return Err("Character profiles require a Realm Shard or World Shard".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn character_routing_requires_the_account_and_uses_default_only_without_maps() {
        let world = Identity::ZERO;
        assert_eq!(
            route_character(Some((7, world)), 7, None, true),
            Some(world)
        );
        assert_eq!(
            route_character(Some((8, world)), 7, Some(world), false),
            None
        );
        assert_eq!(route_character(None, 7, Some(world), true), None);
        assert_eq!(route_character(None, 7, Some(world), false), Some(world));
    }

    const ACCOUNT: u64 = 7;
    const GUID: u64 = 42;
    const CONNECTION: u128 = 9;

    fn world(byte: u8) -> Identity {
        Identity::from_byte_array([byte; 32])
    }

    fn entry() -> CharacterDirectory {
        CharacterDirectory {
            guid: GUID,
            account_id: ACCOUNT,
            world: world(1),
        }
    }

    fn away() -> NativeAway {
        NativeAway {
            account_id: ACCOUNT,
            connection_id: spacetimedb::ConnectionId::from_u128(CONNECTION),
            world: Some(world(1)),
            character_guid: GUID,
            arrival: 1,
        }
    }

    fn claim(entry: Option<&CharacterDirectory>, away: Option<&NativeAway>) -> Option<Identity> {
        session_world(ACCOUNT, GUID, CONNECTION, entry, away)
    }

    #[test]
    fn a_current_world_session_names_its_world_shard() {
        assert_eq!(claim(Some(&entry()), Some(&away())), Some(world(1)));
    }

    #[test]
    fn a_stale_connection_is_not_current() {
        let away = NativeAway {
            connection_id: spacetimedb::ConnectionId::from_u128(CONNECTION + 1),
            ..away()
        };
        assert_eq!(claim(Some(&entry()), Some(&away)), None);
    }

    #[test]
    fn a_replaced_world_session_is_not_current() {
        let away = NativeAway {
            character_guid: GUID + 1,
            ..away()
        };
        assert_eq!(claim(Some(&entry()), Some(&away)), None);
    }

    #[test]
    fn a_character_moved_to_another_world_shard_is_not_current() {
        let entry = CharacterDirectory {
            world: world(2),
            ..entry()
        };
        assert_eq!(claim(Some(&entry), Some(&away())), None);
    }

    #[test]
    fn a_character_of_another_account_is_not_current() {
        let entry = CharacterDirectory {
            account_id: ACCOUNT + 1,
            ..entry()
        };
        assert_eq!(claim(Some(&entry), Some(&away())), None);
    }

    #[test]
    fn a_character_without_a_directory_entry_is_not_current() {
        assert_eq!(claim(None, Some(&away())), None);
    }

    #[test]
    fn an_account_without_an_away_row_is_not_current() {
        assert_eq!(claim(Some(&entry()), None), None);
    }
}
