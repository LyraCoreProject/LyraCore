use spacetimedb::{table, Identity, ReducerContext, SpacetimeType, Table};

use super::directory::{self, game_character_directory, CharacterProfile};
use crate::character::CreateCharacterRefusal;

#[table(accessor = game_character_name,
    index(accessor = by_guid, btree(columns = [guid])),
    index(accessor = by_account, btree(columns = [account_id])),
    index(accessor = by_selection, btree(columns = [selection_id])))]
pub struct CharacterName {
    #[primary_key]
    pub name: String,
    pub account_id: u64,
    pub world: Identity,
    pub selection_id: u64,
    pub guid: u64,
    #[default(0u8)]
    pub race: u8,
    /// A replacement reserves a spelling without taking another Character slot.
    #[default(0u64)]
    pub rename_guid: u64,
}

#[table(accessor = game_character_names_ready)]
pub struct CharacterNamesReady {
    #[primary_key]
    pub world: Identity,
}

#[derive(SpacetimeType, Clone, Copy)]
pub(super) struct NameReport {
    pub revision: u64,
    pub index: u32,
    pub total: u32,
}

#[table(accessor = game_character_name_report)]
pub struct CharacterNameReport {
    #[primary_key]
    pub world: Identity,
    pub revision: u64,
    pub total: u32,
    pub received: Vec<u32>,
}

crate::outside_table_catalog!(
    game_character_name,
    game_character_names_ready,
    game_character_name_report
);

pub(super) fn reported(ctx: &ReducerContext, report: NameReport) -> Result<(), String> {
    if report.total == 0 || report.index >= report.total {
        return Err("invalid Character name report batch".into());
    }
    let ready = ctx.db.game_character_names_ready();
    if ready.world().find(ctx.sender()).is_some() {
        return Ok(());
    }
    let reports = ctx.db.game_character_name_report();
    let old = reports.world().find(ctx.sender());
    if old
        .as_ref()
        .is_some_and(|old| old.revision > report.revision)
    {
        return Ok(());
    }
    let mut progress =
        old.filter(|old| old.revision == report.revision)
            .unwrap_or(CharacterNameReport {
                world: ctx.sender(),
                revision: report.revision,
                total: report.total,
                received: Vec::new(),
            });
    if progress.total != report.total {
        return Err("Character name report batch count changed".into());
    }
    if !progress.received.contains(&report.index) {
        progress.received.push(report.index);
    }
    reports.world().delete(ctx.sender());
    if progress.received.len() == report.total as usize {
        ready.insert(CharacterNamesReady {
            world: ctx.sender(),
        });
    } else {
        reports.insert(progress);
    }
    Ok(())
}

fn available_name(ctx: &ReducerContext, name: &str) -> Result<String, CreateCharacterRefusal> {
    if directory::worlds(ctx).iter().any(|world| {
        ctx.db
            .game_character_names_ready()
            .world()
            .find(*world)
            .is_none()
    }) {
        return Err("World Shard names have not been reported"
            .to_string()
            .into());
    }
    let names = ctx.db.game_character_name();
    let name = name.to_lowercase();
    if names.name().find(&name).is_some() {
        return Err(CreateCharacterRefusal::NameInUse);
    }
    Ok(name)
}

pub(super) fn reserve_rename(
    ctx: &ReducerContext,
    name: &str,
    account_id: u64,
    world: Identity,
    selection_id: u64,
    guid: u64,
) -> Result<(), CreateCharacterRefusal> {
    let name = available_name(ctx, name)?;
    ctx.db.game_character_name().insert(CharacterName {
        name,
        account_id,
        world,
        selection_id,
        guid: 0,
        race: 0,
        rename_guid: guid,
    });
    Ok(())
}

pub(super) fn reserve(
    ctx: &ReducerContext,
    name: &str,
    account_id: u64,
    world: Identity,
    selection_id: u64,
    race: u8,
) -> Result<(), CreateCharacterRefusal> {
    let name = available_name(ctx, name)?;
    let names = ctx.db.game_character_name();
    if !account_has_room(ctx, account_id) {
        return Err(CreateCharacterRefusal::AccountFull);
    }
    // Include pending reservations so two simultaneous first creations cannot
    // pick opposing teams on different World Shards.
    let first = names
        .by_account()
        .filter(account_id)
        .filter(|r| r.rename_guid == 0)
        .min_by_key(|r| (r.guid == 0, r.guid, r.selection_id))
        .map(|r| {
            use super::directory::game_character_profile;
            if r.race != 0 {
                r.race
            } else {
                ctx.db
                    .game_character_profile()
                    .guid()
                    .find(r.guid)
                    .map_or(0, |p| p.race)
            }
        });
    crate::character::check_creation_team(ctx, account_id, race, first)?;
    names.insert(CharacterName {
        name,
        race,
        account_id,
        world,
        selection_id,
        guid: 0,
        rename_guid: 0,
    });
    Ok(())
}

pub(crate) fn account_has_room(ctx: &ReducerContext, account_id: u64) -> bool {
    let names = ctx.db.game_character_name();
    let pending = names
        .by_account()
        .filter(account_id)
        .filter(|name| name.guid == 0 && name.rename_guid == 0)
        .count();
    let existing = ctx
        .db
        .game_character_directory()
        .by_account()
        .filter(account_id)
        .count();
    existing + pending < usize::from(crate::config::server_config(ctx).characters_per_realm)
}

pub(super) fn release_package(ctx: &ReducerContext, name: &str, account_id: u64, world: Identity) {
    let names = ctx.db.game_character_name();
    let name = name.to_lowercase();
    if names.name().find(&name).is_some_and(|row| {
        row.guid == 0 && row.selection_id == 0 && row.account_id == account_id && row.world == world
    }) {
        names.name().delete(name);
    }
}

impl CharacterName {
    fn reserved_for(&self, profile: &CharacterProfile) -> bool {
        self.guid == 0
            && self.account_id == profile.account_id
            && self.world == profile.world
            && (self.rename_guid == 0 || self.rename_guid == profile.guid)
    }
}

pub(super) fn observe(ctx: &ReducerContext, profile: &CharacterProfile) -> Result<(), String> {
    if profile.deleted {
        deleted(ctx, profile.guid);
        return Ok(());
    }
    let names = ctx.db.game_character_name();
    let name = profile.name.to_lowercase();
    if let Some(old) = names.name().find(&name) {
        if old.guid != profile.guid && !old.reserved_for(profile) {
            return Err(format!(
                "Character name conflicts with another reservation: {}",
                profile.name
            ));
        }
    }
    deleted(ctx, profile.guid);
    names.name().delete(&name);
    names.insert(CharacterName {
        name,
        account_id: profile.account_id,
        race: profile.race,
        world: profile.world,
        selection_id: 0,
        guid: profile.guid,
        rename_guid: 0,
    });
    Ok(())
}

pub(super) fn created(
    ctx: &ReducerContext,
    selection_id: u64,
    account_id: u64,
    changes: &[u8],
) -> Result<(), String> {
    if selection_id == 0 {
        return Ok(());
    }
    let names = ctx.db.game_character_name();
    let Some(mut name) = names.by_selection().filter(selection_id).next() else {
        return Ok(());
    };
    if name.world != ctx.sender() || name.account_id != account_id {
        return Err(
            "Character creation reservation belongs to another World Shard or Account".into(),
        );
    }
    let changes: Vec<(u64, bool)> =
        spacetimedb::sats::bsatn::from_slice(changes).map_err(|error| error.to_string())?;
    let [(guid, true)] = changes.as_slice() else {
        return Err("Character creation must report one new Character".into());
    };
    if ctx
        .db
        .game_character_directory()
        .guid()
        .find(*guid)
        .is_none()
    {
        names.name().delete(name.name);
        return Ok(());
    }
    name.guid = *guid;
    name.selection_id = 0;
    names.name().update(name);
    Ok(())
}

pub(super) fn refused(ctx: &ReducerContext, selection_id: u64, world: Identity) {
    if selection_id == 0 {
        return;
    }
    let names = ctx.db.game_character_name();
    let released: Vec<_> = names
        .by_selection()
        .filter(selection_id)
        .filter(|name| name.guid == 0 && name.world == world)
        .map(|name| name.name)
        .collect();
    for name in released {
        names.name().delete(name);
    }
}

pub(super) fn deleted(ctx: &ReducerContext, guid: u64) {
    let names = ctx.db.game_character_name();
    let released: Vec<_> = names.by_guid().filter(guid).map(|name| name.name).collect();
    for name in released {
        names.name().delete(name);
    }
}

#[test]
fn a_replacement_name_is_reserved_only_for_the_renaming_character() {
    let world = Identity::from_byte_array([1; 32]);
    let reservation = CharacterName {
        name: "ada".into(),
        account_id: 7,
        world,
        selection_id: 12,
        guid: 0,
        race: 0,
        rename_guid: 42,
    };
    let mut profile = CharacterProfile {
        guid: 42,
        account_id: 7,
        world,
        revision: 10,
        name: "Ada".into(),
        race: 1,
        class: 9,
        gender: 0,
        deleted: false,
    };
    assert!(reservation.reserved_for(&profile));
    profile.guid = 43;
    assert!(!reservation.reserved_for(&profile));
    profile.guid = 42;
    profile.account_id = 8;
    assert!(!reservation.reserved_for(&profile));
    profile.account_id = 7;
    profile.world = Identity::from_byte_array([2; 32]);
    assert!(!reservation.reserved_for(&profile));
}
