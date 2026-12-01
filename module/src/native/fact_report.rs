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

/// What a World Shard reports about one Character it holds: its Group presence, its guild facts
/// unless the report is a Transfer's departure, and the Package authority of a Package Character.
#[derive(SpacetimeType, Clone)]
pub struct CharacterFacts {
    pub character: PartyCharacter,
    pub guild: Option<GuildFacts>,
    pub package: Option<PackagePartyAuthority>,
}

/// The latest unsent facts of each Character, held by value: a Transfer's source no longer holds
/// the Character when its departure goes out.
#[table(accessor = game_character_fact_report)]
pub struct CharacterFactReport {
    #[primary_key]
    pub guid: u64,
    pub facts: CharacterFacts,
}

/// A World Shard's Peer Report to its Realm Shard.
#[derive(SpacetimeType)]
pub struct FactReport {
    facts: Vec<CharacterFacts>,
}

crate::outside_table_catalog!(game_character_fact_report);

/// Reports the facts of `character`, which this World Shard's World Session holds, with its guild
/// facts unless `to_guild` is false: a Transfer's departure is no guild sign-off.
pub(super) fn report_native(ctx: &ReducerContext, character: PartyCharacter, to_guild: bool) {
    let guild = to_guild
        .then(|| realm_guild::guild_facts(ctx, &character))
        .flatten();
    report(
        ctx,
        CharacterFacts {
            character,
            guild,
            package: None,
        },
    );
}

/// Reports the facts of a Package Character with the authority its Package actions go under.
pub(super) fn report_package(
    ctx: &ReducerContext,
    character: PartyCharacter,
    authority: PackagePartyAuthority,
) {
    let guild = realm_guild::guild_facts(ctx, &character);
    report(
        ctx,
        CharacterFacts {
            character,
            guild,
            package: Some(authority),
        },
    );
}

/// Replaces the unsent facts of the Character and marks them for the Realm Shard.
pub(super) fn report(ctx: &ReducerContext, facts: CharacterFacts) {
    let Some(realm) = realm_shard(ctx) else {
        return;
    };
    let guid = facts.character.guid;
    let rows = ctx.db.game_character_fact_report();
    rows.guid().delete(guid);
    rows.insert(CharacterFactReport { guid, facts });
    report::mark(ctx, realm, &[ReportKey::CharacterFacts(guid)]);
}

/// Builds the next report from the facts of the first of `keys`.
pub(super) fn build(ctx: &ReducerContext, keys: &[ReportKey]) -> Built {
    let rows = ctx.db.game_character_fact_report();
    let facts: Vec<_> = keys
        .iter()
        .map(|key| match key {
            ReportKey::CharacterFacts(guid) => rows.guid().find(guid).map(|row| row.facts),
            _ => None,
        })
        .collect();
    report::fit(
        CallKind::CharacterFacts,
        keys.len(),
        &[],
        0,
        |key_count, _| FactReport {
            facts: facts[..key_count].iter().flatten().cloned().collect(),
        },
    )
}

/// Forgets the facts of `key`, which the Realm Shard accepted. Facts replaced while their report was
/// in flight marked the key again, so they are not among the accepted keys.
pub(crate) fn delivered(ctx: &ReducerContext, key: ReportKey) {
    if let ReportKey::CharacterFacts(guid) = key {
        ctx.db.game_character_fact_report().guid().delete(guid);
    }
}

/// Drops every unsent fact when `peer`, the Realm Shard they were for, is forgotten.
pub(crate) fn forget(ctx: &ReducerContext, peer: spacetimedb::Identity) {
    if realm_shard(ctx).is_none_or(|realm| realm == peer) {
        let rows = ctx.db.game_character_fact_report();
        for guid in rows.iter().map(|row| row.guid).collect::<Vec<_>>() {
            rows.guid().delete(guid);
        }
    }
}

pub(super) fn apply(ctx: &ReducerContext, report: FactReport) -> Result<(), String> {
    directory::require_world(ctx)?;
    #[cfg(feature = "package_test_fixture")]
    {
        let guids = report.facts.iter().map(|facts| facts.character.guid);
        if super::peer_call::fixture::poisoned(ctx, guids) {
            panic!("a debug poison Character is in this Peer Report");
        }
        super::peer_call::fixture::facts_received(ctx, report.facts.len());
    }
    for facts in report.facts {
        let guid = facts.character.guid;
        if let Err(refusal) = admit(ctx, &facts) {
            // A stale report, such as a departure that arrives after the Character moved, changes
            // nothing and holds back no other Character.
            spacetimedb::log::info!("facts of Character {guid} are not applied: {refusal}");
            continue;
        }
        record(ctx, facts)?;
    }
    Ok(())
}

/// Refuses facts of a Character the calling World Shard does not hold: the ownership checks the
/// Group and guild presence receivers make.
fn admit(ctx: &ReducerContext, facts: &CharacterFacts) -> Result<(), String> {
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
    match &facts.package {
        Some(authority) => package_actor::admit(ctx, character, authority.clone()),
        None => realm_party::admit_presence(ctx, character),
    }
}

fn record(ctx: &ReducerContext, facts: CharacterFacts) -> Result<(), String> {
    let CharacterFacts {
        character,
        guild,
        package,
    } = facts;
    let guild = guild.map(|guild| realm_guild::with_character(character.clone(), guild));
    if package.is_some() {
        realm_party::package::record_presence(ctx, character);
        if let Some(guild) = guild {
            package_guild::record_presence(ctx, guild)?;
        }
        return Ok(());
    }
    let guid = character.guid;
    realm_party::record_presence(ctx, character)?;
    if let Some(guild) = guild {
        match realm_guild::admit_presence(ctx, &guild) {
            Ok(true) => realm_guild::record_presence(ctx, guild)?,
            Ok(false) => {}
            Err(refusal) => {
                spacetimedb::log::info!(
                    "guild facts of Character {guid} are not applied: {refusal}"
                );
            }
        }
    }
    Ok(())
}
