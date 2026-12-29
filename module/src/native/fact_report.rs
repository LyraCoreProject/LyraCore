use spacetimedb::{table, ReducerContext, SpacetimeType, Table};

use super::{
    directory::{self, game_character_directory},
    package_actor::{self, PackagePartyAuthority},
    package_guild,
    peer_call::{
        report::{self, Built, ReportKey},
        CallKind,
    },
    realm_guild::{self, GuildFacts},
    realm_party::{self, PartyCharacter},
};
use crate::peer::realm_shard;

/// One part of what a World Shard reports about a Character it holds: its Group presence, or, with
/// `guild`, its guild facts; and the Package authority of a Package Character.
#[derive(SpacetimeType, Clone)]
pub struct CharacterFacts {
    pub character: PartyCharacter,
    pub guild: Option<GuildFacts>,
    pub package: Option<PackagePartyAuthority>,
}

/// The latest unsent Group presence of each Character, held by value: a Transfer's source no longer
/// holds the Character when its departure goes out.
#[table(accessor = game_character_fact_report)]
pub struct CharacterFactReport {
    #[primary_key]
    pub guid: u64,
    pub facts: CharacterFacts,
}

/// The latest unsent guild facts of each Character. They travel apart from its presence, so a
/// departure, which carries none, leaves them to go out, and a guild error holds only them.
#[table(accessor = game_character_guild_fact_report)]
pub struct CharacterGuildFactReport {
    #[primary_key]
    pub guid: u64,
    pub facts: CharacterFacts,
}

/// A World Shard's Peer Report to its Realm Shard.
#[derive(SpacetimeType)]
pub struct FactReport {
    presence: Vec<CharacterFacts>,
    guild: Vec<CharacterFacts>,
}

crate::outside_table_catalog!(game_character_fact_report, game_character_guild_fact_report);

/// Reports the presence of `character`, which this World Shard's World Session holds, and its guild
/// facts unless `to_guild` is false: a Transfer's departure is no guild sign-off.
pub(super) fn report_native(ctx: &ReducerContext, character: PartyCharacter, to_guild: bool) {
    if to_guild {
        report_guild(ctx, &character, None);
    }
    report_presence(
        ctx,
        CharacterFacts {
            character,
            guild: None,
            package: None,
        },
    );
}

/// Reports the presence of a Package Character with the authority its Package actions go under.
pub(super) fn report_package_presence(
    ctx: &ReducerContext,
    character: PartyCharacter,
    authority: PackagePartyAuthority,
) {
    report_presence(
        ctx,
        CharacterFacts {
            character,
            guild: None,
            package: Some(authority),
        },
    );
}

/// Reports the guild facts of a Package Character with the authority its Package actions go under.
pub(super) fn report_package_guild(
    ctx: &ReducerContext,
    character: &PartyCharacter,
    authority: PackagePartyAuthority,
) {
    report_guild(ctx, character, Some(authority));
}

fn report_guild(
    ctx: &ReducerContext,
    character: &PartyCharacter,
    package: Option<PackagePartyAuthority>,
) {
    let Some(guild) = realm_guild::guild_facts(ctx, character) else {
        return;
    };
    report_guild_facts(
        ctx,
        CharacterFacts {
            character: character.clone(),
            guild: Some(guild),
            package,
        },
    );
}

/// Replaces the unsent presence of the Character and marks it for the Realm Shard.
pub(super) fn report_presence(ctx: &ReducerContext, facts: CharacterFacts) {
    let Some(realm) = realm_shard(ctx) else {
        return;
    };
    let guid = facts.character.guid;
    let rows = ctx.db.game_character_fact_report();
    rows.guid().delete(guid);
    rows.insert(CharacterFactReport { guid, facts });
    report::mark(ctx, realm, &[ReportKey::CharacterFacts(guid)]);
}

/// Replaces the unsent guild facts of the Character and marks them for the Realm Shard.
pub(super) fn report_guild_facts(ctx: &ReducerContext, facts: CharacterFacts) {
    let Some(realm) = realm_shard(ctx) else {
        return;
    };
    let guid = facts.character.guid;
    let rows = ctx.db.game_character_guild_fact_report();
    rows.guid().delete(guid);
    rows.insert(CharacterGuildFactReport { guid, facts });
    report::mark(ctx, realm, &[ReportKey::CharacterGuildFacts(guid)]);
}

/// Builds the largest report that fits from the facts of the first of `keys`. A key whose facts
/// are gone counts as carried and goes with nothing.
pub(super) fn build(ctx: &ReducerContext, keys: &[ReportKey]) -> Built {
    let presence_rows = ctx.db.game_character_fact_report();
    let guild_rows = ctx.db.game_character_guild_fact_report();
    let facts: Vec<_> = keys
        .iter()
        .map(|key| match *key {
            ReportKey::CharacterFacts(guid) => {
                (false, presence_rows.guid().find(guid).map(|row| row.facts))
            }
            ReportKey::CharacterGuildFacts(guid) => {
                (true, guild_rows.guid().find(guid).map(|row| row.facts))
            }
            _ => (false, None),
        })
        .collect();
    report::fit(
        CallKind::CharacterFacts,
        keys.len(),
        &[],
        0,
        |key_count, _| {
            let carried = &facts[..key_count];
            let part = |guild: bool| {
                (carried.iter())
                    .filter(|(is_guild, _)| *is_guild == guild)
                    .filter_map(|(_, facts)| facts.clone())
                    .collect()
            };
            FactReport {
                presence: part(false),
                guild: part(true),
            }
        },
    )
}

/// Forgets the facts of `key`, which the Realm Shard accepted. Facts replaced while their report was
/// in flight marked the key again, so they are not among the accepted keys.
pub(crate) fn delivered(ctx: &ReducerContext, key: ReportKey) {
    match key {
        ReportKey::CharacterFacts(guid) => {
            ctx.db.game_character_fact_report().guid().delete(guid);
        }
        ReportKey::CharacterGuildFacts(guid) => {
            ctx.db
                .game_character_guild_fact_report()
                .guid()
                .delete(guid);
        }
        _ => {}
    }
}

/// Drops every unsent fact when `peer`, the Realm Shard they were for, is forgotten, or when this
/// Shard has no World role.
pub(crate) fn forget(ctx: &ReducerContext, peer: spacetimedb::Identity) {
    if realm_shard(ctx).is_some_and(|realm| realm != peer) {
        return;
    }
    let presence = ctx.db.game_character_fact_report();
    for guid in presence.iter().map(|row| row.guid).collect::<Vec<_>>() {
        presence.guid().delete(guid);
    }
    let guild = ctx.db.game_character_guild_fact_report();
    for guid in guild.iter().map(|row| row.guid).collect::<Vec<_>>() {
        guild.guid().delete(guid);
    }
}

pub(super) fn apply(ctx: &ReducerContext, report: FactReport) -> Result<(), String> {
    directory::require_world(ctx)?;
    #[cfg(feature = "package_test_fixture")]
    {
        let guids = (report.presence.iter().chain(&report.guild)).map(|facts| facts.character.guid);
        if super::peer_call::fixture::poisoned(ctx, guids) {
            spacetimedb::trap("a debug poison Character is in this Peer Report");
        }
        super::peer_call::fixture::facts_received(ctx, report.presence.len() + report.guild.len());
    }
    for facts in report.presence {
        if admitted(ctx, &facts) {
            record_presence(ctx, facts)?;
        }
    }
    for facts in report.guild {
        #[cfg(feature = "package_test_fixture")]
        if super::peer_call::fixture::guild_facts_poisoned(ctx, facts.character.guid) {
            spacetimedb::trap("debug poison guild facts are in this Peer Report");
        }
        if admitted(ctx, &facts) {
            record_guild(ctx, facts)?;
        }
    }
    Ok(())
}

/// Whether the calling World Shard holds the Character. A stale report, such as a departure that
/// arrives after the Character moved, changes nothing and holds back no other Character.
fn admitted(ctx: &ReducerContext, facts: &CharacterFacts) -> bool {
    match admit(ctx, facts) {
        Ok(admitted) => admitted,
        Err(refusal) => {
            spacetimedb::log::info!(
                "facts of Character {} are not applied: {refusal}",
                facts.character.guid
            );
            false
        }
    }
}

/// Refuses facts of a Character the calling World Shard does not hold: the ownership checks the
/// Group and guild presence receivers make. False when an old World Session's offline guild facts
/// must not sign off the Character's newer World Session.
fn admit(ctx: &ReducerContext, facts: &CharacterFacts) -> Result<bool, String> {
    let character = &facts.character;
    let entry = (ctx.db.game_character_directory().guid())
        .find(character.guid)
        .ok_or("Character is not in the directory")?;
    if entry.world != ctx.sender()
        || character.world != ctx.sender()
        || entry.account_id != character.account_id
    {
        return Err("World Shard does not hold this Character".into());
    }
    match (&facts.package, &facts.guild) {
        (Some(authority), _) => {
            package_actor::admit(ctx, character, authority.clone()).map(|()| true)
        }
        (None, None) => realm_party::admit_presence(ctx, character).map(|()| true),
        (None, Some(guild)) => realm_guild::admit_presence(
            ctx,
            &realm_guild::with_character(character.clone(), guild.clone()),
        ),
    }
}

fn record_presence(ctx: &ReducerContext, facts: CharacterFacts) -> Result<(), String> {
    if facts.package.is_some() {
        realm_party::package::record_presence(ctx, facts.character);
        return Ok(());
    }
    realm_party::record_presence(ctx, facts.character)
}

fn record_guild(ctx: &ReducerContext, facts: CharacterFacts) -> Result<(), String> {
    let Some(guild) = facts.guild else {
        return Ok(());
    };
    let guild = realm_guild::with_character(facts.character, guild);
    if facts.package.is_some() {
        package_guild::record_presence(ctx, guild)
    } else {
        realm_guild::record_presence(ctx, guild).map(|_| ())
    }
}
