use lyracore_protocol::{
    codec,
    messages::vanilla::{
        opcodes::{ClientOpcodeMessage, ServerOpcodeMessage},
        FriendResult, CMSG_WHO,
    },
    AwayStatus,
};
use lyracore_shared::{chat::chat_tag_for, faction::same_team};
use spacetimedb::{ConnectionId, ReducerContext, Table};

use super::{
    directory::game_character_profile,
    game_native_player,
    realm_party::{game_party_character, PartyCharacter},
    who::{WhoCandidate, WhoFilter},
    NativeWorldConnection, Rollback, Unhandled,
};
use crate::{
    chat::{game_character_contact, ContactRefusal},
    game_area, game_world_entity,
    guild::{game_guild, game_guild_member},
    Character,
};

pub(super) fn receive(
    ctx: &ReducerContext,
    connection: &NativeWorldConnection,
    guid: u64,
    message: ClientOpcodeMessage,
) -> Result<(), Unhandled> {
    let actor = || super::available_entity(ctx, guid);
    let id = connection.connection_id;
    let handled: Result<(), Rollback> = match message {
        ClientOpcodeMessage::CMSG_WHO(request) => {
            let actor = actor()?;
            who(ctx, id, guid, actor.race(), actor.account_id, &request)?;
            Ok(())
        }
        ClientOpcodeMessage::CMSG_FRIEND_LIST => {
            let actor = actor()?;
            prune_deleted(ctx, actor.guid);
            friend_list(ctx, id, actor.guid, actor.race(), actor.account_id).map_err(Rollback::from)
        }
        ClientOpcodeMessage::CMSG_ADD_FRIEND(request) => {
            add(ctx, id, actor()?, &request.name, false)
        }
        ClientOpcodeMessage::CMSG_ADD_IGNORE(request) => {
            add(ctx, id, actor()?, &request.name, true)
        }
        ClientOpcodeMessage::CMSG_DEL_FRIEND(request) => {
            remove(ctx, id, actor()?, request.guid.guid(), false)
        }
        ClientOpcodeMessage::CMSG_DEL_IGNORE(request) => {
            remove(ctx, id, actor()?, request.guid.guid(), true)
        }
        other => return Err(Unhandled::Declined(other)),
    };
    Ok(handled?)
}

pub(super) fn name_query(
    ctx: &ReducerContext,
    guid: u64,
) -> Result<Option<lyracore_protocol::messages::vanilla::SMSG_NAME_QUERY_RESPONSE>, String> {
    let facts = crate::helpers::character_by_guid(ctx, guid)
        .map(|character| {
            (
                character.name,
                character.race,
                character.gender,
                character.class,
            )
        })
        .or_else(|| {
            crate::peer::realm_shard(ctx)?;
            let profile = ctx
                .db
                .game_character_profile()
                .guid()
                .find(guid)
                .filter(|profile| !profile.deleted)?;
            Some((profile.name, profile.race, profile.gender, profile.class))
        });
    facts
        .map(|(name, race, gender, class)| {
            codec::build_name_query_response(guid, name, race, gender, class)
                .map_err(|error| error.to_string())
        })
        .transpose()
}

fn online(ctx: &ReducerContext, character: &Character) -> Option<codec::FriendOnline> {
    let owner = super::world_session(ctx, character.guid)?;
    let entity = ctx
        .db
        .game_world_entity()
        .guid()
        .find(character.guid)
        .filter(|_| owner.teleport != Some(super::teleport::NativeTeleport::WorldPort));
    Some(match entity {
        Some(entity) => codec::FriendOnline {
            away: match chat_tag_for(entity.player_flags) {
                1 => AwayStatus::Afk,
                2 => AwayStatus::Dnd,
                _ => AwayStatus::None,
            },
            zone_id: entity.zone_id,
            level: entity.level.min(u32::from(u8::MAX)) as u8,
            class: entity.class(),
        },
        None => codec::FriendOnline {
            away: AwayStatus::None,
            zone_id: character.zone_id,
            level: character.level,
            class: character.class,
        },
    })
}

fn reported_security(reported: Option<u8>, fallback: impl FnOnce() -> u8) -> u8 {
    reported.unwrap_or_else(fallback)
}

fn remote_security(ctx: &ReducerContext, account_id: u64) -> u8 {
    use super::realm_report::game_remote_social_rank;
    let reported = ctx
        .db
        .game_remote_social_rank()
        .account_id()
        .find(account_id)
        .map(|row| row.security);
    reported_security(reported, || crate::auth::gm_level(ctx, account_id))
}

fn remote_online(
    ctx: &ReducerContext,
    guid: u64,
    limit: u8,
) -> Option<(Listing, codec::FriendOnline)> {
    let character = ctx.db.game_party_character().guid().find(guid)?;
    if ctx
        .db
        .game_character_profile()
        .guid()
        .find(guid)
        .is_some_and(|profile| profile.deleted)
    {
        return None;
    }
    let fields = friend_online(&character)?;
    Some((
        Listing::for_character(ctx, guid, remote_security(ctx, character.account_id), limit),
        fields,
    ))
}

fn target_race(ctx: &ReducerContext, guid: u64) -> Option<u8> {
    if crate::peer::realm_shard(ctx).is_some() {
        if let Some(profile) = ctx.db.game_character_profile().guid().find(guid) {
            return (!profile.deleted).then_some(profile.race);
        }
    }
    crate::helpers::character_by_guid(ctx, guid).map(|character| character.race)
}

fn target_online(
    ctx: &ReducerContext,
    guid: u64,
    limit: u8,
) -> Option<(Listing, codec::FriendOnline)> {
    crate::helpers::character_by_guid(ctx, guid)
        .and_then(|character| {
            let fields = online(ctx, &character)?;
            Some((
                Listing::for_character(
                    ctx,
                    guid,
                    crate::auth::gm_level(ctx, character.account_id),
                    limit,
                ),
                fields,
            ))
        })
        .or_else(|| crate::peer::realm_shard(ctx).and_then(|_| remote_online(ctx, guid, limit)))
}

fn named(ctx: &ReducerContext, name: &str) -> Option<(u64, u8)> {
    let name = super::character::player_name(name)?;
    let local = crate::helpers::character_by_name(ctx, &name)
        .map(|character| (character.guid, character.race));
    if crate::peer::realm_shard(ctx).is_none() {
        return local;
    }
    let mut matches = std::collections::BTreeMap::new();
    if let Some((guid, race)) = local {
        matches.insert(guid, race);
    }
    for profile in ctx
        .db
        .game_character_profile()
        .iter()
        .filter(|profile| !profile.deleted && profile.name.eq_ignore_ascii_case(&name))
    {
        matches.insert(profile.guid, profile.race);
    }
    (matches.len() == 1)
        .then(|| matches.into_iter().next())
        .flatten()
}

#[spacetimedb::reducer]
pub fn set_session_invisibility_rank(
    ctx: &ReducerContext,
    guid: u64,
    rank: Option<u8>,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let mut player = super::world_session(ctx, guid).ok_or("Character is offline")?;
    let security = crate::auth::gm_level(ctx, player.account_id);
    if security == 0 || rank.is_some_and(|r| r == 0 || r > security) {
        return Err("Invisibility rank must be within the staff account's security level".into());
    }
    player.invisibility_rank = rank;
    player.update(ctx);
    Ok(())
}

#[derive(Clone, Copy)]
pub(super) struct Listing {
    security: u8,
    rank: u8,
    limit: u8,
}

impl Listing {
    pub(super) fn for_character(ctx: &ReducerContext, guid: u64, security: u8, limit: u8) -> Self {
        let rank = if security == 0 {
            None
        } else {
            super::world_session(ctx, guid).and_then(|player| player.invisibility_rank)
        };
        Self {
            security,
            rank: rank.unwrap_or(security),
            limit,
        }
    }

    // MasterPlayer::IsVisibleGloballyFor applies the invisibility rank only to staff.
    fn globally_visible(self, viewer: u8) -> bool {
        viewer == 0 || self.rank <= viewer
    }

    pub(super) fn listed_for(self, viewer: u8) -> bool {
        self.globally_visible(viewer) && (viewer != 0 || self.security <= self.limit)
    }
}

fn shows_presence(viewer: u8, subject: Listing, same_faction: bool) -> bool {
    subject.listed_for(viewer) && (viewer != 0 || same_faction)
}

fn friend_added(
    viewer: u8,
    same_faction: bool,
    target: Option<(Listing, codec::FriendOnline)>,
) -> (FriendResult, Option<codec::FriendOnline>) {
    let Some((subject, fields)) = target.filter(|(rank, _)| rank.globally_visible(viewer)) else {
        return (FriendResult::AddedOffline, None);
    };
    // GetFriendInfo can still
    // clear the details after HandleAddFriendOpcode chose ADDED_ONLINE.
    (
        FriendResult::AddedOnline,
        shows_presence(viewer, subject, same_faction).then_some(fields),
    )
}

fn friend_list(
    ctx: &ReducerContext,
    connection: ConnectionId,
    owner: u64,
    race: u8,
    account_id: u64,
) -> Result<(), String> {
    let viewer = crate::auth::gm_level(ctx, account_id);
    let limit = crate::config::server_config(ctx).gm_level_in_who_list;
    let mut friends = Vec::new();
    for contact in ctx
        .db
        .game_character_contact()
        .by_owner()
        .filter(owner)
        .filter(|contact| !contact.is_ignore)
    {
        let online = target_race(ctx, contact.target_guid).and_then(|other_race| {
            let (subject, fields) = target_online(ctx, contact.target_guid, limit)?;
            shows_presence(viewer, subject, same_team(race, other_race)).then_some(fields)
        });
        friends.push(codec::FriendView {
            guid: contact.target_guid,
            online: online.is_some(),
            away: online
                .as_ref()
                .map_or(AwayStatus::None, |online| online.away),
            zone_id: online.as_ref().map_or(0, |online| online.zone_id),
            level: online.as_ref().map_or(0, |online| online.level),
            class: online.as_ref().map_or(0, |online| online.class),
        });
    }
    // PlayerSocialMap iterates by player GUID, independent of insertion order.
    friends.sort_unstable_by_key(|friend| friend.guid);
    super::send(
        ctx,
        connection,
        ServerOpcodeMessage::SMSG_FRIEND_LIST(Box::new(codec::build_friend_list_response(
            &friends,
        ))),
        false,
    )
}

fn ignore_list(ctx: &ReducerContext, connection: ConnectionId, owner: u64) -> Result<(), String> {
    let mut ignored: Vec<u64> = ctx
        .db
        .game_character_contact()
        .by_owner()
        .filter(owner)
        .filter(|contact| contact.is_ignore)
        .map(|contact| contact.target_guid)
        .collect();
    ignored.sort_unstable();
    super::send(
        ctx,
        connection,
        ServerOpcodeMessage::SMSG_IGNORE_LIST(Box::new(codec::build_ignore_list_response(
            &ignored,
        ))),
        false,
    )
}

fn result(
    ctx: &ReducerContext,
    connection: ConnectionId,
    result: FriendResult,
    guid: u64,
    online: Option<codec::FriendOnline>,
) {
    let (opcode, body) = codec::build_friend_status_raw(result, guid, online);
    super::send_raw(ctx, connection, opcode, body, false);
}

fn refused(refusal: ContactRefusal, guid: u64, is_ignore: bool) -> Rollback {
    let result = match (refusal, is_ignore) {
        (ContactRefusal::AddSelf, false) => FriendResult::SelfX,
        (ContactRefusal::AddSelf, true) => FriendResult::IgnoreSelf,
        (ContactRefusal::AlreadyOnList, false) => FriendResult::Already,
        (ContactRefusal::AlreadyOnList, true) => FriendResult::IgnoreAlready,
        (ContactRefusal::ListFull, false) => FriendResult::ListFull,
        (ContactRefusal::ListFull, true) => FriendResult::IgnoreFull,
        (ContactRefusal::NotOnList, true) => FriendResult::IgnoreNotFound,
        (ContactRefusal::NotOnList, false) => FriendResult::NotFound,
        (ContactRefusal::Enemy, _) => FriendResult::Enemy,
    };
    let (opcode, body) = codec::build_friend_status_raw(result, guid, None);
    Rollback::replies(
        vec![lyracore_protocol::world::Packet { opcode, body }],
        refusal.as_tag(),
    )
}

fn add(
    ctx: &ReducerContext,
    connection: ConnectionId,
    actor: crate::WorldEntity,
    name: &str,
    is_ignore: bool,
) -> Result<(), Rollback> {
    // vmangos answers nothing for a name no Character has.
    let Some((target_guid, race)) = named(ctx, name) else {
        return Ok(());
    };
    let guid = actor.guid;
    let account_id = actor.account_id;
    let same_faction = same_team(actor.race(), race);
    crate::chat::add_contact(ctx, actor, target_guid, is_ignore, Some(race))
        .map_err(|refusal| refused(refusal, target_guid, is_ignore))?;
    let (status, online) = if is_ignore {
        super::realm_party::presence(ctx, guid, true);
        (FriendResult::IgnoreAdded, None)
    } else {
        friend_added(
            crate::auth::gm_level(ctx, account_id),
            same_faction,
            target_online(
                ctx,
                target_guid,
                crate::config::server_config(ctx).gm_level_in_who_list,
            ),
        )
    };
    result(ctx, connection, status, target_guid, online);
    Ok(())
}

fn remove(
    ctx: &ReducerContext,
    connection: ConnectionId,
    actor: crate::WorldEntity,
    target: u64,
    is_ignore: bool,
) -> Result<(), Rollback> {
    let guid = actor.guid;
    match crate::chat::remove_contact(ctx, actor, target, is_ignore) {
        Ok(()) if is_ignore => super::realm_party::presence(ctx, guid, true),
        Ok(()) | Err(ContactRefusal::NotOnList) => {}
        Err(refusal) => return Err(refused(refusal, target, is_ignore)),
    }
    result(
        ctx,
        connection,
        if is_ignore {
            FriendResult::IgnoreRemoved
        } else {
            FriendResult::Removed
        },
        target,
        None,
    );
    Ok(())
}

pub(super) fn login_lists(
    ctx: &ReducerContext,
    connection: ConnectionId,
    account_id: u64,
    guid: u64,
) -> Result<(), String> {
    prune_deleted(ctx, guid);
    if let Some(character) = crate::helpers::character_by_guid(ctx, guid) {
        friend_list(ctx, connection, guid, character.race, account_id)?;
        ignore_list(ctx, connection, guid)?;
    }
    Ok(())
}

pub(super) fn enter(
    ctx: &ReducerContext,
    account_id: u64,
    guid: u64,
    entry: crate::character::WorldEntry,
) {
    super::directory::changed(ctx, account_id, guid, true);
    if entry == crate::character::WorldEntry::Login {
        presence(ctx, guid, true);
    }
}

pub(super) fn presence(ctx: &ReducerContext, guid: u64, present: bool) {
    if crate::peer::realm_shard(ctx).is_some() {
        return;
    }
    let Some(subject) = crate::helpers::character_by_guid(ctx, guid) else {
        return;
    };
    let fields = if present { online(ctx, &subject) } else { None };
    notify_presence(
        ctx,
        guid,
        crate::auth::gm_level(ctx, subject.account_id),
        subject.race,
        fields,
    );
}

fn notify_presence(
    ctx: &ReducerContext,
    guid: u64,
    security: u8,
    race: u8,
    fields: Option<codec::FriendOnline>,
) {
    let subject = Listing::for_character(
        ctx,
        guid,
        security,
        crate::config::server_config(ctx).gm_level_in_who_list,
    );
    for contact in ctx
        .db
        .game_character_contact()
        .by_target()
        .filter(guid)
        .filter(|contact| !contact.is_ignore && contact.owner_guid != guid)
    {
        let Some(owner) = super::world_session(ctx, contact.owner_guid) else {
            continue;
        };
        if crate::helpers::character_by_guid(ctx, owner.character_guid).is_some_and(|owner| {
            shows_presence(
                crate::auth::gm_level(ctx, owner.account_id),
                subject,
                same_team(owner.race, race),
            )
        }) {
            result(
                ctx,
                owner.connection_id,
                if fields.is_some() {
                    FriendResult::Online
                } else {
                    FriendResult::Offline
                },
                guid,
                fields.clone(),
            );
        }
    }
}

// The source clears Member Stats during a transfer. Friends retain the last
// online status until a real logout, even if the session closes in transit.
pub(super) fn friend_presence_changed(
    previous: Option<&PartyCharacter>,
    current: &PartyCharacter,
) -> bool {
    previous.is_some_and(|old| old.online) != current.online
}

pub(super) fn projected_presence(
    ctx: &ReducerContext,
    previous: Option<&PartyCharacter>,
    character: &PartyCharacter,
) {
    let fields = friend_online(character);
    if !friend_presence_changed(previous, character)
        || (character.online && fields.is_none())
        || ctx
            .db
            .game_character_profile()
            .guid()
            .find(character.guid)
            .is_some_and(|profile| profile.deleted)
    {
        return;
    }
    notify_presence(
        ctx,
        character.guid,
        remote_security(ctx, character.account_id),
        character.race,
        fields,
    );
}

/// A Character counts as online to friends once its presence carries Member Stats.
fn friend_online(character: &PartyCharacter) -> Option<codec::FriendOnline> {
    character
        .online
        .then(|| {
            character
                .stats
                .as_ref()
                .map(|stats| stats.friend_online(character.class, character.chat_tag))
        })
        .flatten()
}

fn prune_deleted(ctx: &ReducerContext, guid: u64) {
    if crate::peer::realm_shard(ctx).is_none() {
        return;
    }
    let contacts = ctx.db.game_character_contact();
    for contact in contacts.by_owner().filter(guid).collect::<Vec<_>>() {
        if ctx
            .db
            .game_character_profile()
            .guid()
            .find(contact.target_guid)
            .is_some_and(|profile| profile.deleted)
        {
            contacts.id().delete(contact.id);
        }
    }
}

pub(super) fn deleted(ctx: &ReducerContext, guid: u64) {
    let contacts = ctx.db.game_character_contact();
    for contact in contacts.by_target().filter(guid).collect::<Vec<_>>() {
        if let Some(owner) = super::world_session(ctx, contact.owner_guid) {
            result(
                ctx,
                owner.connection_id,
                if contact.is_ignore {
                    FriendResult::IgnoreRemoved
                } else {
                    FriendResult::Removed
                },
                guid,
                None,
            );
        }
        contacts.id().delete(contact.id);
    }
}

fn who(
    ctx: &ReducerContext,
    connection: ConnectionId,
    guid: u64,
    race: u8,
    account_id: u64,
    request: &CMSG_WHO,
) -> Result<(), Rollback> {
    let Some(mut filter) = WhoFilter::from_request(race, request) else {
        return Ok(());
    };
    if crate::auth::gm_level(ctx, account_id) > 0
        || crate::package_config::enabled(ctx, "social", "AllowTwoSide.WhoList")
    {
        filter.allow_both_teams();
    }
    if super::realm_communication::who(ctx, connection, &filter)? {
        return Ok(());
    }
    let matches = who_matches(ctx, guid, account_id, &filter, None)
        .into_iter()
        .map(|(_, view)| view)
        .collect::<Vec<_>>();
    let total = who_total(ctx.db.game_native_player().count(), matches.len());
    let (opcode, body) = codec::build_who_response_counted(&matches, total);
    super::send_raw(ctx, connection, opcode, body, false);
    Ok(())
}

pub(super) fn who_total(online: u64, matched: usize) -> u32 {
    if online > codec::WHO_LISTED as u64 {
        u32::try_from(online).unwrap_or(u32::MAX)
    } else {
        matched as u32
    }
}

fn same_battleground(viewer: Option<(u32, u64)>, zone: u32, instance: u64) -> bool {
    viewer.is_none_or(|(own_zone, own_instance)| zone != own_zone || instance == own_instance)
}

pub(super) fn who_matches(
    ctx: &ReducerContext,
    guid: u64,
    account_id: u64,
    filter: &WhoFilter<'_>,
    realm_viewer: Option<(u8, u8)>,
) -> Vec<(u64, codec::WhoPlayerView)> {
    let viewer = reported_security(realm_viewer.map(|v| v.0), || {
        crate::auth::gm_level(ctx, account_id)
    });
    let limit = crate::config::server_config(ctx).gm_level_in_who_list;
    // Each battleground map has one World owner. On that World compare instances
    // only when the client supplied a zone list.
    let battle = if filter.zones.is_empty() {
        None
    } else {
        crate::battleground::player(ctx, guid)
            .filter(|seat| seat.entered)
            .and_then(|seat| {
                ctx.db
                    .game_world_entity()
                    .guid()
                    .find(guid)
                    .map(|unit| (unit.zone_id, seat.instance_id))
            })
    };
    let reads_zones = filter.search_strings.iter().any(|s| !s.is_empty());
    let locale = if reads_zones {
        realm_viewer.map_or_else(|| super::locale::session(ctx, account_id), |v| v.1)
    } else {
        0
    };
    let character_by_guid = crate::helpers::characters_by_guid(ctx);
    let has_guilds = ctx.db.game_guild_member().count() != 0;
    let mut matches = Vec::new();
    for player in ctx.db.game_native_player().iter() {
        if player.teleport == Some(super::teleport::NativeTeleport::WorldPort) {
            continue;
        }
        let Some(entity) = ctx
            .db
            .game_world_entity()
            .guid()
            .find(player.character_guid)
        else {
            continue;
        };
        let security = crate::auth::gm_level(ctx, player.account_id);
        let listing = Listing {
            security,
            rank: player.invisibility_rank.unwrap_or(security),
            limit,
        };
        if !same_battleground(battle, entity.zone_id, entity.instance_id)
            || !listing.listed_for(viewer)
        {
            continue;
        }
        let Some(character) = character_by_guid(player.character_guid) else {
            continue;
        };
        let guild = has_guilds
            .then(|| crate::guild::member(ctx, character.guid))
            .flatten()
            .and_then(|member| ctx.db.game_guild().guild_id().find(member.guild_id))
            .map_or_else(String::new, |guild| guild.name);
        let zone_name = if reads_zones {
            ctx.db
                .game_area()
                .id()
                .find(entity.zone_id)
                .map_or_else(String::new, |mut area| {
                    super::locale::apply(
                        ctx,
                        locale,
                        lyracore_shared::constants::localized_text::AREA,
                        entity.zone_id,
                        &mut area.name,
                    );
                    area.name
                })
        } else {
            String::new()
        };
        if super::who::matches(
            filter,
            &WhoCandidate {
                name: &character.name,
                guild_name: &guild,
                race: entity.race(),
                class: entity.class(),
                level: entity.level.min(u32::from(u8::MAX)) as u8,
                zone_id: entity.zone_id,
                zone_name: &zone_name,
            },
        ) {
            matches.push((
                character.guid,
                codec::WhoPlayerView {
                    name: character.name,
                    guild,
                    level: entity.level.min(u32::from(u8::MAX)) as u8,
                    class: entity.class(),
                    race: entity.race(),
                    zone_id: entity.zone_id,
                },
            ));
        }
    }
    matches
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_friends_and_who_use_realm_rank_even_without_a_local_account() {
        let gm = Listing {
            security: reported_security(Some(4), || 0),
            rank: 4,
            limit: 3,
        };
        assert!(!shows_presence(0, gm, true));
        assert!(gm.listed_for(reported_security(Some(4), || 0)));
        assert!(!gm.listed_for(reported_security(Some(0), || 4)));
        assert_eq!(reported_security(None, || 2), 2);
    }

    fn default_listing(rank: u8) -> Listing {
        Listing {
            security: rank,
            rank,
            limit: 3,
        }
    }

    #[test]
    fn staff_rank_and_public_listing_limit_are_independent() {
        let gm = Listing {
            security: 3,
            rank: 1,
            limit: 2,
        };
        assert!(!gm.listed_for(0));
        assert!(gm.listed_for(1));
        assert!(!default_listing(3).listed_for(1));
        assert!(Listing { limit: 3, ..gm }.listed_for(0));
        assert!(!shows_presence(0, gm, true));
    }

    fn online_friend(rank: u8) -> (Listing, codec::FriendOnline) {
        (
            default_listing(rank),
            codec::FriendOnline {
                away: AwayStatus::Dnd,
                zone_id: 12,
                level: 60,
                class: 1,
            },
        )
    }

    #[test]
    fn a_filtered_battleground_zone_only_lists_the_requesters_instance() {
        assert!(!same_battleground(Some((3277, 43)), 3277, 45));
        assert!(same_battleground(Some((3277, 43)), 3277, 43));
        assert!(same_battleground(Some((3277, 43)), 12, 0));
        assert!(same_battleground(None, 3277, 45));
    }

    #[test]
    fn who_total_switches_to_population_above_the_list_limit() {
        assert_eq!(who_total(49, 2), 2);
        assert_eq!(who_total(50, 2), 50);
        assert_eq!(who_total(100, 0), 100);
    }

    #[test]
    fn lists_and_notifications_share_the_staff_and_faction_limits() {
        assert!(shows_presence(0, default_listing(3), true));
        assert!(!shows_presence(0, default_listing(4), true));
        assert!(!shows_presence(0, default_listing(0), false));
        assert!(!shows_presence(1, default_listing(2), true));
        assert!(shows_presence(4, default_listing(4), false));
        assert!(shows_presence(5, default_listing(4), true));
    }

    #[test]
    fn a_higher_ranked_friend_is_added_offline_for_staff() {
        for target in [Some(online_friend(2)), None] {
            let (status, fields) = friend_added(1, true, target);
            assert_eq!(status, FriendResult::AddedOffline);
            assert!(fields.is_none());
        }
        let (status, fields) = friend_added(2, true, Some(online_friend(2)));
        assert_eq!(status, FriendResult::AddedOnline);
        assert_eq!(fields.unwrap().zone_id, 12);
    }

    #[test]
    fn cross_faction_friend_permission_does_not_grant_presence() {
        let (status, fields) = friend_added(0, false, Some(online_friend(0)));
        assert_eq!(status, FriendResult::AddedOnline);
        assert!(fields.is_none());
        let (_, fields) = friend_added(1, false, Some(online_friend(0)));
        assert!(fields.is_some());
    }

    #[test]
    fn an_ordinary_player_adds_unlisted_staff_online_with_zero_details() {
        let (status, fields) = friend_added(0, true, Some(online_friend(4)));
        assert_eq!(status, FriendResult::AddedOnline);
        let (_, body) = codec::build_friend_status_raw(status, 77, fields);
        assert_eq!(&body[9..], &[0; 13]);
    }
}
