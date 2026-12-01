use std::ops::Deref;

use spacetimedb::{
    reducer, table, table::OutboxTable, Identity, ReducerContext, SpacetimeType, Table,
};

/// Another Shard of this Realm that may call this Shard's `idc_` reducers.
#[table(accessor = game_peer_shard)]
pub struct PeerShard {
    #[primary_key]
    pub database: Identity,
    pub name: String,
    /// Set once a hello between the two Shards succeeded, which shows that each lists the other.
    pub confirmed: bool,
}

pub(crate) fn is_peer(ctx: &ReducerContext, identity: Identity) -> bool {
    ctx.db.game_peer_shard().database().find(identity).is_some()
}

fn confirm(ctx: &ReducerContext, database: Identity) {
    let peers = ctx.db.game_peer_shard();
    if let Some(peer) = peers.database().find(database) {
        peers.database().update(PeerShard {
            confirmed: true,
            ..peer
        });
    }
}

// A Shard only greets the Shards it lists, so an accepted hello confirms both listings.
#[reducer]
pub fn idc_peer_hello(ctx: &ReducerContext) -> Result<(), String> {
    if !is_peer(ctx, ctx.sender()) {
        return Err("caller is not a Peer Shard".into());
    }
    confirm(ctx, ctx.sender());
    Ok(())
}

/// The most BSATN bytes one outbox row may hold. Read `docs/danger-zones.md#peer-message-ceiling`
/// before raising it.
pub(crate) const MESSAGE_CEILING_BYTES: usize = 1 << 20;

/// A message to a Peer Shard larger than [`MESSAGE_CEILING_BYTES`]; nothing was queued.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct OversizedMessage {
    pub(crate) outbox: &'static str,
    pub(crate) bytes: usize,
}

impl std::fmt::Display for OversizedMessage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "a {} message of {} bytes exceeds the {MESSAGE_CEILING_BYTES} byte ceiling between Shards",
            self.outbox, self.bytes
        )
    }
}

impl From<OversizedMessage> for String {
    fn from(oversized: OversizedMessage) -> Self {
        oversized.to_string()
    }
}

/// Refuses `row` for the outbox `table` when it would exceed [`MESSAGE_CEILING_BYTES`].
pub(crate) fn check<H, T>(_table: &H, row: &T::Row) -> Result<(), OversizedMessage>
where
    H: Deref<Target = OutboxTable<T>>,
    T: Table,
{
    let bytes = spacetimedb::sats::bsatn::to_len(row).expect("an outbox row encodes");
    if bytes > MESSAGE_CEILING_BYTES {
        return Err(OversizedMessage {
            outbox: T::TABLE_NAME,
            bytes,
        });
    }
    Ok(())
}

/// Queues `row` in the outbox `table`. Every outbox insert goes through here, so no message the
/// Host would refuse can wedge its lane.
pub(crate) fn queue<H, T>(table: H, row: T::Row) -> Result<T::Row, OversizedMessage>
where
    H: Deref<Target = OutboxTable<T>>,
    T: Table,
{
    check(&table, &row)?;
    Ok(table.insert(row))
}

#[table(accessor = game_peer_hello, outbox(crate::remote_bindings::peer::idc_peer_hello))]
pub struct PeerHello {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    #[target]
    pub database: crate::remote_bindings::peer::Identity,
}

// A refusal leaves the listing as it is: the other Shard's own hello may have confirmed it already.
#[reducer(on_result(game_peer_hello))]
pub fn peer_hello_answered(ctx: &ReducerContext, hello: PeerHello, result: Result<(), String>) {
    if result.is_ok() {
        confirm(ctx, hello.database.0);
    }
}

/// Lists `database` as a Peer Shard and sends it a hello, which confirms the listing once that
/// Shard lists this one too.
#[reducer]
pub fn operator_add_peer_shard(
    ctx: &ReducerContext,
    database: Identity,
    name: String,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    if database == ctx.database_identity() {
        return Err("a Shard cannot be its own Peer Shard".into());
    }
    let peers = ctx.db.game_peer_shard();
    peers.database().delete(database);
    peers.insert(PeerShard {
        database,
        name,
        confirmed: false,
    });
    queue(
        ctx.db.game_peer_hello(),
        PeerHello {
            id: 0,
            database: crate::remote_bindings::peer::Identity(database),
        },
    )?;
    Ok(())
}

/// Peer Shard work that removal would strand. Only rows on this Shard count; see
/// `docs/character-transfer.md#removing-a-peer-shard`.
struct PendingToward {
    transfer_messages: usize,
    transfer_arrivals: usize,
    package_relocation_messages: usize,
    package_relocation_arrivals: usize,
}

impl PendingToward {
    fn of(ctx: &ReducerContext, shard: Identity) -> Self {
        use crate::native::{package_relocation, transfer_arriving_from, transfer_pending_toward};
        Self {
            transfer_messages: transfer_pending_toward(ctx, shard),
            transfer_arrivals: transfer_arriving_from(ctx, shard),
            package_relocation_messages: package_relocation::pending_toward(ctx, shard),
            package_relocation_arrivals: package_relocation::arriving_from(ctx, shard),
        }
    }

    fn counts(&self) -> [(usize, &'static str); 4] {
        [
            (self.transfer_messages, "Transfer message(s)"),
            (self.transfer_arrivals, "Transfer arrival(s)"),
            (
                self.package_relocation_messages,
                "Package relocation message(s)",
            ),
            (
                self.package_relocation_arrivals,
                "Package relocation arrival(s)",
            ),
        ]
    }

    fn is_empty(&self) -> bool {
        self.counts().iter().all(|(count, _)| *count == 0)
    }
}

impl std::fmt::Display for PendingToward {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let pending = self
            .counts()
            .into_iter()
            .filter(|(count, _)| *count > 0)
            .map(|(count, stream)| format!("{count} {stream}"))
            .collect::<Vec<_>>()
            .join(", ");
        write!(f, "Peer Shard still has unfinished work: {pending}")
    }
}

#[reducer]
pub fn operator_remove_peer_shard(ctx: &ReducerContext, database: Identity) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let peers = ctx.db.game_peer_shard();
    if peers.database().find(database).is_none() {
        return Err("not a Peer Shard".into());
    }
    let pending = PendingToward::of(ctx, database);
    if !pending.is_empty() {
        return Err(pending.to_string());
    }
    peers.database().delete(database);
    Ok(())
}

/// What this Shard holds of its Realm. Without a row the Shard holds the whole Realm.
#[derive(SpacetimeType, Clone, Copy, PartialEq)]
pub enum ShardRole {
    /// Logon, Accounts, Sessions and the Login Queue; `world` is the default World Shard.
    Realm { world: Identity },
    /// Characters and the world. World Sessions arrive from `realm` by Handoff.
    World { realm: Identity },
}

#[table(accessor = game_shard_role)]
pub struct ShardRoleRow {
    #[primary_key]
    pub id: u8,
    pub role: ShardRole,
}

crate::outside_table_catalog!(game_peer_shard, game_peer_hello, game_shard_role);

pub(crate) fn role(ctx: &ReducerContext) -> Option<ShardRole> {
    ctx.db.game_shard_role().id().find(0).map(|row| row.role)
}

pub(crate) fn world_shard(ctx: &ReducerContext) -> Option<Identity> {
    match role(ctx) {
        Some(ShardRole::Realm { world }) => Some(world),
        _ => None,
    }
}

pub(crate) fn realm_shard(ctx: &ReducerContext) -> Option<Identity> {
    match role(ctx) {
        Some(ShardRole::World { realm }) => Some(realm),
        _ => None,
    }
}

/// Refuses a caller other than `expected`, the Shard this role names.
pub(crate) fn require_sender(
    ctx: &ReducerContext,
    expected: Option<Identity>,
) -> Result<(), String> {
    if expected.is_some_and(|expected| expected == ctx.sender() && is_peer(ctx, expected)) {
        Ok(())
    } else {
        Err("caller is not a Peer Shard".into())
    }
}

fn holds_realm_state(ctx: &ReducerContext) -> bool {
    use crate::{auction::game_auction, guild::petition::game_guild_petition};
    crate::native::realm_guild::has_local_guilds(ctx)
        || ctx.db.game_guild_petition().iter().next().is_some()
        || ctx.db.game_auction().iter().next().is_some()
}

#[reducer]
pub fn operator_set_shard_role(
    ctx: &ReducerContext,
    role: Option<ShardRole>,
) -> Result<(), String> {
    crate::helpers::require_operator(ctx)?;
    let roles = ctx.db.game_shard_role();
    roles.id().delete(0);
    let Some(role) = role else {
        return Ok(());
    };
    let (ShardRole::Realm { world: peer } | ShardRole::World { realm: peer }) = role;
    if !is_peer(ctx, peer) {
        return Err("the Shard a role names must be a Peer Shard".into());
    }
    if matches!(role, ShardRole::World { .. }) && holds_realm_state(ctx) {
        return Err(
            "this Shard holds guilds, guild petitions or Listings, and a populated Realm \
            cannot be split in place (ADR 0010 decision 11)"
                .into(),
        );
    }
    roles.insert(ShardRoleRow { id: 0, role });
    if matches!(role, ShardRole::World { .. }) {
        crate::native::directory::report_characters(ctx);
    }
    Ok(())
}
