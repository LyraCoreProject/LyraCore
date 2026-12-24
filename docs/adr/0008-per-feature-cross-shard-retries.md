# 0008. Cross-Shard retries and revision fences stay per feature

Accepted, 2026-11-11. [ADR 0010](./0010-peer-call-channel.md#adr-0008) supersedes the retry
decision for calls that use the shared channel. Revision fences remain specific to each feature.

In November 2026, `module/src/native/` held twelve scheduled retry tables, each paired with a
reducer that reinserted a refused cross-Shard call, and about a dozen hand-written revision
comparisons. The review rejected a shared retry module and fence helper. Each feature kept its
retry table and reducer, and each stream chose its own fence comparison.

## Why the retries stay separate

- A retry table stores its feature's typed outbox row, and each outbox table binds one remote
  reducer. A shared retry needs a new table that names its target outbox by kind and dispatches on
  it.
- At the time, removing a table aborted publish. The twelve tables would have needed to stay
  after a drain. See the [change in SpacetimeDB 2.14](#what-would-reopen-this).
- `module/build.rs` finds scheduled tables by scanning source text for the virtual clock registry
  and the table catalogue. A macro that generated the table and reducer pair would be invisible to
  it.
- The pairs differ on purpose. Mail routes a retried parcel again and does not send it to its old
  target. The Package guild stream retries invitations only, and drops one whose target left the
  Peer Shards. Auction retries both settlements and deliveries. Transfer waits 30 seconds, for the
  reason its comment gives.

A retry policy fix is therefore a few lines at each site.

## Why the fences differ

A stream whose rows each carry their own revision refuses an equal revision: guild projections,
guild membership records and Character profiles. The Group stream accepts an equal revision,
because one update carries many rows at one revision, and both a roster and the absent list of that
update can write the same membership row. One comparison rule for both would drop valid Group
updates.

## What would reopen this

A SpacetimeDB release that lets one outbox table target several reducers, or that lets a Module
drop a table, removes the first two reasons.

Note, 2026-11-29: the second reason does not hold on SpacetimeDB 2.14, which drops a table the
Module no longer declares when the table is empty. See
[Removing a table](../danger-zones.md#removing-a-table).
