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

/// Refuses a caller other than the host. SpacetimeDB 2.14 lets a database's owner call an
/// `on_result` reducer, which the host calls as `Identity::ZERO`, so the Operator could forge a result.
pub(crate) fn require_host_result(ctx: &ReducerContext) -> Result<(), String> {
    if ctx.sender() == Identity::ZERO {
        Ok(())
    } else {
        Err("only the host delivers a call's result".into())
    }
}

/// The most BSATN bytes one outbox row may hold. Read `docs/danger-zones.md#peer-message-ceiling`
/// before raising it.
pub(crate) const MESSAGE_CEILING_BYTES: usize = 1 << 20;

/// A message to a Peer Shard larger than its limit; nothing was queued.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct OversizedMessage {
    pub(crate) outbox: &'static str,
    pub(crate) bytes: usize,
    /// [`MESSAGE_CEILING_BYTES`] less the margin its sender keeps.
    pub(crate) limit: usize,
}

impl std::fmt::Display for OversizedMessage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "a {} message of {} bytes exceeds the {} bytes allowed between Shards",
            self.outbox, self.bytes, self.limit
        )
    }
}

impl From<OversizedMessage> for String {
    fn from(oversized: OversizedMessage) -> Self {
        oversized.to_string()
    }
}

/// Refuses `bytes` for `outbox` when it exceeds [`MESSAGE_CEILING_BYTES`] less `margin`, which a
/// sender keeps for bytes it adds after it measures.
pub(crate) fn fits(
    outbox: &'static str,
    bytes: usize,
    margin: usize,
) -> Result<(), OversizedMessage> {
    let limit = MESSAGE_CEILING_BYTES.saturating_sub(margin);
    if bytes > limit {
        return Err(OversizedMessage {
            outbox,
            bytes,
            limit,
        });
    }
    Ok(())
}

/// Refuses `row` for the outbox `table` when it would exceed [`MESSAGE_CEILING_BYTES`].
pub(crate) fn check<H, T>(_table: &H, row: &T::Row) -> Result<(), OversizedMessage>
where
    H: Deref<Target = OutboxTable<T>>,
    T: Table,
{
    let bytes = spacetimedb::sats::bsatn::to_len(row).expect("an outbox row encodes");
    fits(T::TABLE_NAME, bytes, 0)
}

/// Queues `row` in the outbox `table`, so no message the Host would refuse can wedge its lane.
/// Every outbox insert goes through here except those `RAW_OUTBOX_INSERTS` in `tripwires.rs` lists.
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
pub fn peer_hello_answered(
    ctx: &ReducerContext,
    hello: PeerHello,
    result: Result<(), String>,
) -> Result<(), String> {
    crate::peer::require_host_result(ctx)?;
    if result.is_ok() {
        confirm(ctx, hello.database.0);
    }
    Ok(())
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
    if world_shard(ctx).is_some() && crate::native::directory::worlds(ctx).contains(&database) {
        crate::native::realm_report::report_everything(ctx, database);
    }
    Ok(())
}

/// Peer Shard work that removal would strand. Only rows on this Shard count; see
/// `docs/character-transfer.md#removing-a-peer-shard`.
struct PendingToward {
    transfer_departures: usize,
    transfer_messages: usize,
    transfer_arrivals: usize,
    package_relocation_messages: usize,
    package_relocation_arrivals: usize,
    mail_parcels: usize,
    auction_work: usize,
    guild_work: usize,
    party_work: usize,
}

impl PendingToward {
    fn of(ctx: &ReducerContext, shard: Identity) -> Self {
        use crate::native::{
            package_relocation, transfer_arriving_from, transfer_departures_toward,
            transfer_pending_toward,
        };
        Self {
            transfer_departures: transfer_departures_toward(ctx, shard),
            transfer_messages: transfer_pending_toward(ctx, shard),
            transfer_arrivals: transfer_arriving_from(ctx, shard),
            package_relocation_messages: package_relocation::pending_toward(ctx, shard),
            package_relocation_arrivals: package_relocation::arriving_from(ctx, shard),
            mail_parcels: crate::native::realm_mail::pending_toward(ctx, shard),
            auction_work: crate::native::realm_auction::pending_toward(ctx, shard),
            guild_work: crate::native::realm_petition::pending_toward(ctx, shard),
            party_work: crate::native::realm_party::pending_toward(ctx, shard),
        }
    }

    fn counts(&self) -> [(usize, &'static str); 9] {
        [
            (self.transfer_departures, "Transfer departure(s)"),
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
            (self.mail_parcels, "Mail parcel(s)"),
            (self.auction_work, "auction transaction(s) or answer(s)"),
            (self.guild_work, "guild transaction(s) or command(s)"),
            (self.party_work, "Group request(s) or Realm chat line(s)"),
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
    crate::native::peer_call::report::forget(ctx, database);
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
    match role {
        ShardRole::World { .. } => crate::native::directory::report_characters(ctx),
        ShardRole::Realm { .. } => {
            for world in crate::native::directory::worlds(ctx) {
                crate::native::realm_report::report_everything(ctx, world);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{fits, OversizedMessage, MESSAGE_CEILING_BYTES};

    #[test]
    fn a_message_fits_up_to_the_ceiling_less_the_margin_its_sender_keeps() {
        const MARGIN: usize = 64 * 1024;
        let limit = MESSAGE_CEILING_BYTES - MARGIN;
        assert_eq!(fits("game_peer_hello", MESSAGE_CEILING_BYTES, 0), Ok(()));
        assert_eq!(fits("game_native_transfer", limit, MARGIN), Ok(()));
        assert_eq!(
            fits("game_native_transfer", limit + 1, MARGIN),
            Err(OversizedMessage {
                outbox: "game_native_transfer",
                bytes: limit + 1,
                limit,
            })
        );
    }
}
