//! The Realm authenticates World Sessions and supplies the original party. All
//! three maps share one host so an invitation, a free slot and a match change
//! in the same transaction. Only the actor's World can check interaction range.

use lyracore_protocol::codec;
use lyracore_shared::battleground as shared;
use spacetimedb::{Identity, ReducerContext, SpacetimeType, Table};

use crate::battleground::{
    self,
    queue::{self, Applicant},
};
use crate::native::{
    self,
    directory::{self, game_character_directory, game_map_owner},
    peer_call,
    realm_party::{self, game_party_character},
    realm_shard::game_native_away,
};
use crate::peer::{realm_shard, require_sender, world_shard};

fn common_owner<T: Copy + Eq>(mut owners: impl Iterator<Item = T>) -> Option<T> {
    let first = owners.next()?;
    owners.all(|owner| owner == first).then_some(first)
}

pub(crate) fn host(ctx: &ReducerContext) -> Option<Identity> {
    if crate::peer::role(ctx).is_none() {
        return Some(ctx.database_identity());
    }
    let owners = ctx.db.game_map_owner();
    if owners.iter().next().is_none() {
        // A Realm with a single default World needs no map assignments.
        return Some(world_shard(ctx).unwrap_or_else(|| ctx.database_identity()));
    }
    common_owner(
        [
            shared::ALTERAC_VALLEY,
            shared::WARSONG_GULCH,
            shared::ARATHI_BASIN,
        ]
        .into_iter()
        .filter_map(shared::map_of)
        .filter_map(|map| owners.map_id().find(map).map(|owner| owner.world)),
    )
}

pub(crate) fn serves(ctx: &ReducerContext, map: u32) -> bool {
    host(ctx).is_some_and(|owner| {
        let owners = ctx.db.game_map_owner();
        owners.iter().next().is_none()
            || owners
                .map_id()
                .find(map)
                .is_some_and(|row| row.world == owner)
    })
}

#[derive(SpacetimeType)]
pub(crate) struct List {
    pub map: u32,
    pub npc: u64,
}
#[derive(SpacetimeType)]
pub(crate) struct Join {
    pub map: u32,
    pub wanted: u32,
    pub party: bool,
    pub exit: u32,
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub o: f32,
}
#[derive(SpacetimeType)]
pub(crate) struct Port {
    pub map: u32,
    pub enter: bool,
}
#[derive(SpacetimeType)]
pub(crate) struct Execute {
    pub request: Request,
    pub roster: Option<Vec<Option<Applicant>>>,
}
#[derive(SpacetimeType)]
pub(crate) struct Reply {
    pub guid: u64,
    pub opcode: u16,
    pub body: Vec<u8>,
}
#[derive(SpacetimeType)]
pub(crate) struct Deliver {
    pub guid: u64,
    pub connection: u128,
    pub opcode: u16,
    pub body: Vec<u8>,
}
#[derive(SpacetimeType)]
pub(crate) struct Admit {
    pub guid: u64,
    pub connection: u128,
    pub map: u32,
    pub instance: u64,
    pub expires: i64,
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub o: f32,
    pub status: Vec<u8>,
}

#[derive(SpacetimeType)]
pub(crate) enum Action {
    List(List),
    Join(Join),
    Port(Port),
    Status,
    Login,
    Level(u8),
}

#[derive(SpacetimeType)]
pub(crate) struct Request {
    actor: Applicant,
    account: u64,
    connection: u128,
    source: Identity,
    action: Action,
}

#[derive(SpacetimeType)]
pub(crate) enum Message {
    Request(Request),
    Execute(Execute),
    Reply(Reply),
    Deliver(Deliver),
    Admit(Admit),
    Announce(String),
    Broadcast(String),
    Offline(u64),
}

impl peer_call::Call for Message {
    const KIND: peer_call::CallKind = peer_call::CallKind::Battleground;
    fn subject(&self) -> String {
        let guid = match self {
            Self::Announce(_) | Self::Broadcast(_) => return "battleground announcement".into(),
            Self::Offline(guid) => *guid,
            Self::Request(request) | Self::Execute(Execute { request, .. }) => request.actor.guid,
            Self::Reply(Reply { guid, .. })
            | Self::Deliver(Deliver { guid, .. })
            | Self::Admit(Admit { guid, .. }) => *guid,
        };
        format!("battleground for Character {guid}")
    }
}

pub(crate) fn join(
    ctx: &ReducerContext,
    guid: u64,
    map: u32,
    wanted: u32,
    party: bool,
    (exit, [x, y, z, o]): (u32, [f32; 4]),
) -> bool {
    submit(
        ctx,
        guid,
        Action::Join(Join {
            map,
            wanted,
            party,
            exit,
            x,
            y,
            z,
            o,
        }),
    )
}

fn needs_realm(local_host: bool, action: &Action) -> bool {
    // Even a leader on the match host may have party members on other Worlds.
    !local_host || matches!(action, Action::Join(Join { party: true, .. }))
}

pub(crate) fn submit(ctx: &ReducerContext, guid: u64, action: Action) -> bool {
    let Some(realm) = realm_shard(ctx) else {
        return false;
    };
    let Some(owner) = host(ctx) else { return false };
    if !needs_realm(owner == ctx.database_identity(), &action) {
        return false;
    }
    let Some(session) = native::world_session(ctx, guid) else {
        return false;
    };
    let Some(character) = crate::helpers::character_by_guid(ctx, guid) else {
        return false;
    };
    let request = Request {
        actor: Applicant {
            guid,
            level: character.level,
            race: character.race,
            deserter: queue::deserter(ctx, guid),
        },
        account: session.account_id,
        connection: session.connection_id.to_u128(),
        source: ctx.database_identity(),
        action,
    };
    peer_call::send(ctx, realm, &Message::Request(request));
    true
}

fn member(ctx: &ReducerContext, guid: u64, actor: Applicant) -> Option<Applicant> {
    if guid == actor.guid {
        return Some(actor);
    }
    let character = ctx.db.game_party_character().guid().find(guid)?;
    if !realm_party::online(ctx, guid) {
        return None;
    }
    let (level, deserter) = character.stats?.battleground_eligibility();
    Some(Applicant {
        guid,
        level,
        race: character.race,
        deserter,
    })
}

fn forward(ctx: &ReducerContext, request: Request, owner: Identity) -> Result<(), String> {
    let guid = request.actor.guid;
    let current = directory::current_world(ctx, request.account, guid, request.connection);
    if world_shard(ctx).is_none()
        || ctx.sender() != request.source
        || current != Some(request.source)
    {
        return Err("battleground request from a stale World Session".into());
    }
    let roster = if matches!(request.action, Action::Join(Join { party: true, .. })) {
        let Some(own) = crate::group::group_of(ctx, guid) else {
            return Ok(());
        };
        Some(
            crate::group::members_of(ctx, own.group_id)
                .into_iter()
                .map(|m| member(ctx, m.character_guid, request.actor))
                .collect(),
        )
    } else {
        None
    };
    peer_call::send(ctx, owner, &Message::Execute(Execute { request, roster }));
    Ok(())
}

fn execute(ctx: &ReducerContext, request: Request, roster: Option<Vec<Option<Applicant>>>) {
    let actor = request.actor;
    let guid = actor.guid;
    match request.action {
        Action::List(List { map, npc }) => {
            if let Some(template) = battleground::playable_on(ctx, map) {
                let (bracket, instances) =
                    battleground::listing_for_level(ctx, actor.level, &template);
                let (opcode, body) = codec::build_battlefield_list(npc, map, bracket, &instances);
                reply(ctx, guid, opcode, body);
            }
        }
        Action::Join(Join {
            map,
            wanted,
            exit,
            x,
            y,
            z,
            o,
            ..
        }) => {
            if let Some(template) = battleground::playable_on(ctx, map) {
                if let Err(reason) =
                    queue::enqueue(ctx, actor, &template, wanted, roster, (exit, [x, y, z, o]))
                {
                    super::refuse(ctx, guid, reason);
                }
            }
        }
        Action::Port(Port { map, enter }) => {
            if let Some(kind) = shared::kind_of_map(map) {
                if enter {
                    queue::reserve(ctx, actor, kind, request.source, request.connection);
                } else {
                    queue::leave(ctx, guid, kind, true);
                }
            }
        }
        Action::Status => {
            for slot in battleground::statuses(ctx, guid) {
                super::status(ctx, guid, &slot);
            }
        }
        Action::Login => battleground::session_began(ctx, guid),
        Action::Level(level) => queue::level_changed(ctx, guid, level),
    }
}

pub(crate) fn reply(ctx: &ReducerContext, guid: u64, opcode: u16, body: Vec<u8>) {
    if let Some(realm) = realm_shard(ctx).filter(|_| !native::has_world_session(ctx, guid)) {
        peer_call::send(ctx, realm, &Message::Reply(Reply { guid, opcode, body }));
    } else {
        native::send_raw_to_character(ctx, guid, opcode, body);
    }
}

/// A Transfer changes the away record's World without ending its session.
/// Only a closing or replaced session starts the queue's offline grace period.
pub(in crate::native) fn away_ended(ctx: &ReducerContext, guid: u64, world: Option<Identity>) {
    if let Some(owner) =
        host(ctx).filter(|owner| Some(*owner) != world.or_else(|| world_shard(ctx)))
    {
        peer_call::send(ctx, owner, &Message::Offline(guid));
    }
}

pub(crate) fn announce(ctx: &ReducerContext, line: &str) {
    if let Some(realm) = realm_shard(ctx).filter(|_| host(ctx) == Some(ctx.database_identity())) {
        peer_call::send(ctx, realm, &Message::Announce(line.into()));
    }
}

pub(crate) fn admit(ctx: &ReducerContext, source: Identity, message: Message) {
    peer_call::send(ctx, source, &message);
}

pub(in crate::native) fn answered(
    ctx: &ReducerContext,
    target: Identity,
    message: Message,
    outcome: peer_call::Outcome,
) -> peer_call::Answer {
    if let Message::Admit(port) = message {
        if !matches!(outcome, peer_call::Outcome::Accepted) {
            queue::refused_port(ctx, target, &port);
        }
    }
    // Replaying a command could overtake a later decline or logout.
    peer_call::Answer::Settled
}

pub(in crate::native) fn apply(ctx: &ReducerContext, message: Message) -> Result<(), String> {
    let owner = host(ctx).ok_or("no common battleground host")?;
    match message {
        Message::Offline(guid) => {
            require_sender(ctx, realm_shard(ctx))?;
            if owner == ctx.database_identity() && !native::has_world_session(ctx, guid) {
                queue::session_ended(ctx, guid);
            }
        }
        Message::Announce(line) => {
            require_sender(ctx, world_shard(ctx).map(|_| owner))?;
            let broadcast = Message::Broadcast(line);
            for world in directory::worlds(ctx) {
                if world != owner {
                    peer_call::send(ctx, world, &broadcast);
                }
            }
        }
        Message::Broadcast(line) => {
            require_sender(ctx, realm_shard(ctx))?;
            super::announce_local(ctx, &line);
        }
        Message::Request(request) => return forward(ctx, request, owner),
        Message::Execute(Execute { request, roster }) => {
            require_sender(ctx, realm_shard(ctx))?;
            if owner != ctx.database_identity() {
                return Err("not the battleground host".into());
            }
            execute(ctx, request, roster);
        }
        Message::Reply(Reply { guid, opcode, body }) => {
            require_sender(ctx, world_shard(ctx).map(|_| owner))?;
            let Some(entry) = ctx.db.game_character_directory().guid().find(guid) else {
                return Ok(());
            };
            let Some(away) = ctx
                .db
                .game_native_away()
                .account_id()
                .find(entry.account_id)
            else {
                return Ok(());
            };
            let connection = away.connection_id.to_u128();
            if let Some(world) = directory::current_world(ctx, entry.account_id, guid, connection) {
                peer_call::send(
                    ctx,
                    world,
                    &Message::Deliver(Deliver {
                        guid,
                        connection,
                        opcode,
                        body,
                    }),
                );
            }
        }
        Message::Deliver(Deliver {
            guid,
            connection,
            opcode,
            body,
        }) => {
            require_sender(ctx, realm_shard(ctx))?;
            if native::world_session(ctx, guid)
                .is_some_and(|session| session.connection_id.to_u128() == connection)
            {
                native::send_raw_to_character(ctx, guid, opcode, body);
            }
        }
        Message::Admit(Admit {
            guid,
            connection,
            map,
            instance,
            expires,
            x,
            y,
            z,
            o,
            status,
        }) => {
            require_sender(ctx, realm_shard(ctx).map(|_| owner))?;
            let session = native::world_session(ctx, guid).ok_or("battleground session ended")?;
            if session.connection_id.to_u128() != connection
                || session.teleport.is_some()
                || crate::time::now(ctx).to_micros_since_unix_epoch() >= expires
                || queue::deserter(ctx, guid)
            {
                return Err("stale battleground admission".into());
            }
            battleground::prepare_transfer(ctx, guid);
            native::send_raw_to_character(ctx, guid, codec::SMSG_BATTLEFIELD_STATUS_OPCODE, status);
            crate::world::transfer_to_battleground(ctx, guid, map, instance, [x, y, z, o])
                .map_err(|error| error.to_string())?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_split_realm_needs_one_owner_for_all_configured_battlegrounds() {
        assert_eq!(common_owner([7, 7, 7].into_iter()), Some(7));
        assert_eq!(common_owner([7].into_iter()), Some(7));
        assert_eq!(common_owner([7, 8, 7].into_iter()), None);
        assert_eq!(common_owner(std::iter::empty::<u8>()), None);
    }

    #[test]
    fn requests_follow_the_match_host_and_group_joins_always_consult_the_realm() {
        let join = |party| {
            Action::Join(Join {
                map: 489,
                wanted: 0,
                party,
                exit: 1,
                x: 0.,
                y: 0.,
                z: 0.,
                o: 0.,
            })
        };
        for action in [
            join(false),
            Action::List(List { map: 489, npc: 13 }),
            Action::Port(Port {
                map: 489,
                enter: true,
            }),
            Action::Status,
            Action::Login,
            Action::Level(20),
        ] {
            assert!(needs_realm(false, &action));
            assert!(!needs_realm(true, &action));
        }
        assert!(needs_realm(false, &join(true)));
        assert!(needs_realm(true, &join(true)));
    }

    #[test]
    fn a_group_join_round_trips_with_its_source_and_return_point() {
        let source = Identity::from_byte_array([4; 32]);
        let actor = Applicant {
            guid: 11,
            race: 1,
            level: 19,
            deserter: false,
        };
        let message = Message::Execute(Execute {
            request: Request {
                actor,
                account: 21,
                connection: 37,
                source,
                action: Action::Join(Join {
                    map: 489,
                    wanted: 3,
                    party: true,
                    exit: 1,
                    x: 0.5,
                    y: 1.5,
                    z: 2.5,
                    o: 3.5,
                }),
            },
            roster: Some(vec![Some(actor), None]),
        });
        let bytes = spacetimedb::sats::bsatn::to_vec(&message).unwrap();
        let Message::Execute(Execute { request, roster }) = peer_call::decode(&bytes).unwrap()
        else {
            panic!("expected queue command")
        };
        assert_eq!(
            (request.source, request.connection, request.actor.guid),
            (source, 37, 11)
        );
        assert!(matches!(roster.as_deref(), Some([Some(_), None])));
        let Action::Join(join) = request.action else {
            panic!("expected join")
        };
        assert_eq!(
            (join.map, join.wanted, join.party, join.exit),
            (489, 3, true, 1)
        );
        assert_eq!([join.x, join.y, join.z, join.o], [0.5, 1.5, 2.5, 3.5]);
    }
}
