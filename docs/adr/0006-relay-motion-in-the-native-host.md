# 0006. Relay player motion in the Native Host

Proposed, 2026-11-03. Implemented in the [Native Host and Module](../architecture.md#native-host-migration).
[ADR 0013](./0013-volatile-tables.md) amends decision 5. From stage 4, a Host crash loses a
Character's motion since the last save.
Decision 9 is withdrawn.

A Shard runs its transactions one at a time on one writer thread. On 2026-11-03 the dense
benchmark sent about 1,900 movement requests a second at 1,000 players, against about 35 scheduled
ticks. Batching those requests in the Host cut transactions 16 times but writer time only
6%: the cost is the Module's work for each heartbeat, not the transaction around it. Player motion
is the largest stream of requests and the one with the least gameplay in it, so it leaves the
writer. This follows the sidecar pattern SpacetimeDB describes for work that need not be a
transaction: keep the fast path out of the database and cross into it on purpose.

## Decisions

1. The Native Host relays a mover's movement messages to the mover's AOI Grant holders itself,
   from the Router it already keeps. The Module still owns AOI Grants, visibility, every gameplay
   rule and all durable state. The Host decides no Gate; it only skips work the Module permits it
   to skip.
2. A Motion Permit, one Module row per World Session, allows the relay. The Module holds it while
   the Character moves on foot and freely: alive or a ghost, not on a taxi, a Transport or a
   loading screen, and not held in place. While a creature or pet attacks the Character, every
   heartbeat must reach the Module for chase and melee checks. The Module checks the permit again
   for both victims when the attacker switches targets and for the last victim when it stops.
   It withdraws the permit in the transaction that ends any
   of those, and when the World Session leaves the world. Without a permit, movement takes the
   Module path, which relays each movement in the transaction that applies it (since 2026-11-29;
   it was staged for a 50 ms motion tick before). A call can return before the Feed routes its
   packets. The writer numbers each update the Feed receives and records the latest number for the
   calling connection. A Host relay waits for the Feed to route that update. Other connections can
   relay in the meantime. Two updates can share a disk offset, so the numbers count updates even
   when the transaction saved no rows.
3. The Host checks what the Module's movement Gate checks before it relays: a client movement
   opcode, a complete MovementInfo with finite position, no Transport flag, and a client time newer
   than the last accepted one. A message that fails goes to the Module, which decides.
4. The Module still receives every movement except heartbeats, and one heartbeat sample a second,
   or sooner after 4 yards of drift, through `native_world_motion`. Facing and pitch reach it
   because melee and spell Gates read the Character's orientation. It applies them as it applies
   any movement and sends no relay of its own. Exploration, rest, breath, fatigue, AOI cell
   changes, aura and channel breaks, fall damage and movement scoring run on those messages.
5. The Module's position for a moving Character can trail the client by up to one sample. It
   already trailed by up to 4 yards before this change, because heartbeats within that drift did
   not write the entity. The sample drift matches it, so Range Gates such as the 9-yard melee
   leeway keep their existing tolerance. Originally a crash lost at most the motion
   since the last sample. Under [ADR 0013](./0013-volatile-tables.md), a crash loses motion since
   the last save.
6. Host relays use the delivery path of Module packets, including Coalescible Motion thinning for
   slow readers. The Host writes queued relays every 20 ms, and every 28 ms while they go to 150
   connections or more, so one write carries many movers instead of one socket write per heartbeat
   per recipient. A connection keeps at most one
   queued Coalescible Motion relay after its last discrete one, so a client that floods heartbeats
   adds no routing work. The Feed sends ready relays before it applies a permit change or routes
   movement that the Module sent for a connection with an earlier relay still queued.
   Withdrawing a permit also sends any waiting relays accepted under that permit before the
   withdrawal’s packets. Otherwise a later grant could replay the old pose after a teleport.
7. Movement opcode lists the Host and Module share live in `native-host/src/motion_opcodes.rs`.
   A Module test checks them against `lyracore-shared`.
8. A Module must be published before a Host that subscribes to `game_native_motion_permit`. An
   older Host ignores permits and leaves every movement on the Module path.
9. **Withdrawn, 2026-12-14.** An observer more than 40 yards from a mover got only every second
   relayed heartbeat, and one more than 80 yards away every fourth. vmangos sends each queued
   movement update to every observer, so the Host now does the same at every distance.
10. **On trial, 2026-12-30.** With `LYRACORE_BEAT=1` in the environment of the Host, output on a busy
   Shard shares the writes of the relays, and moves run in a Beat. Without it, nothing here applies.
   A socket write costs much more than its bytes. A single move finds cold processor caches, and it
   wakes the writer, the reader of the commits and the session for itself alone. The rules:
   - A Shard is busy while it gets 100 `native_world_motion` calls a second or more. Otherwise
     nothing waits, and the Host does the same as without the setting.
   - Relays go out every 20 ms, whatever the number of connections. A connection whose last write
     carried five relays or more sees a crowd and sits out the next time.
   - All output waits for the connection's next relays, except an answer to a player's own request
     and output that needs the connection's task: a cipher, a Handoff, a close. A move is no such
     request.
   - A move is still its own call, with its own timestamp from its arrival, its own commit and its
     own undo. Moves that wait run in the middle of the pause between two relays, so that the next
     write carries their output. 32 waiting moves start a Beat at once.
   - Every other call to the Shard first runs the moves that wait, so the order of all calls stays.
     When a player sends another request, the Host runs the Beat and waits for that player's moves
     first. A publish, a Handoff, a logout and a Shard Stop are such calls.
   - Relays do not wait for a Beat. They leave before the Shard runs the move, as before.
   - A Host crash also loses the moves that wait, at most one pause of them.

## Rejected

- **Batching movement requests without the Host relay.** Batching cut the transaction count
  by a factor of 16 and writer time by 6%. Movement reached observers 10 to 25% later.
- **A separate database for movement or combat.** Combat, spells and aggro read positions in the
  same transaction as the rest of the game. Splitting them by function trades the writer limit for
  stale reads without cross-database rollback. Region Shards remain the way to add writers.
- **AOI derivation in the Host now.** AOI Grants grow with the square of a crowd. Moving
  their calculation out of the writer was deferred pending measurements. The rows were durable
  at the time of this decision and are now volatile under ADR 0013.

## Evidence

The A/B runs used a disposable Host seeded from the 2026-11-03 nightly backup, with the
Realm, World and Instance Shards of the live Realm. Main is `e9253fe7`; the change also rebuilds a
moving entity's Grants only for viewers in cells that enter or leave its reach. Observer movement
lag is client-measured, p95; writer is the World Shard's.

| Run | Players | Main lag | Main writer | Relay lag | Relay writer |
| --- | --- | --- | --- | --- | --- |
| Dense, 15 yd, 500 ms heartbeat | 600 | 100 ms | 43% | 36 ms | 33% |
| | 800 | 156 ms | 62% | 70 ms | 47% |
| | 1,000 | 203 ms, 923 connected | 74% | 142 ms, 1,000 connected | 62% |
| Spread, 600 yd, 200 ms, combat | 600 | 216 ms | 97% | 24 ms | 87% |
| | 800 | 391 ms, 694 connected | 96% | 25 ms, 800 connected | 99% |

These runs predate two changes: facing and pitch now reach the Module, and samples follow 4 yards
of drift instead of 8. With those changes and Grants kept one cell beyond the AOI, dense 1,000
measured 72 ms at 43% writer, and spread 800 measured 25 ms at 86%.

In the spread runs creature AI keeps the writer busy, and movement lag no longer depends on it.
The repository does not include the raw reports.
