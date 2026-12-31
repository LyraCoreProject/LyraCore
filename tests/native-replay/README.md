# Native rules replay

Run [the replay command](../../docs/testing.md#native-rules-replay) on Linux. The command
builds the same Module and bindings from this checkout for WASM and the Native Host.
Only scratch copies of the bindings and Module have tracing and the three waypoint reducers.
Each case runs the WASM exports through Wasmtime and loads the native rules in a fresh Shard.
Both databases are in memory. The command never opens a listening port.

## Add a case

Put one JSON object per line in `cases/<name>.jsonl`. Use synthetic data only. Never use a captured
client packet or a row from a world database. Names beginning with `$` are fixture steps.
For example, these steps open two sessions, send a chat message and try an invalid chat type.

```json
{"call":"$pair"}
{"call":"gw_send_chat","args":[[1,null],0,7,"hello"]}
{"call":"gw_send_chat","args":[[1,null],255,7,"bad type"],"expect":"error"}
```

Each case starts with `init`. The default is a successful call 10 ms after the previous one.
Set `ms` for a different interval and `connection` for a client. `$restart` clears live state and
calls Shard Start. We check money, XP, level, position, inventory, mail, quests and reputation across
the restart. The payment case also checks the postage and the effect of retrying after a lost reply.

Every reducer except `init` runs twice. The first run fails after its last write, so whatever the rules
hold between calls has to survive an undo. After a timer call the replay deletes the row of the timer, as
the Host does. `$finish` deletes the first row of a table, for example of an outbox.
`$load` gives rows to the import, which writes this table alone. `$insert` writes past the rules, so they
forget all that they hold. The next call arms their watchers again. `$rows` checks how many rows a table has.
`$pending` calls the one-shot timers that wait. A repeating timer such as `tick_melee` runs only where a step
calls it.

Only the rules check the arguments that the world sockets pass. So before the first call of each of the eight
Host entry points, the replay sends it [wrong bytes](src/arguments.rs). These calls must change nothing.

The remaining probes use the registered argument types and the examples in `samples.json`.
A probe can commit or return an error. Inspect `coverage.tsv` for the counts of calls, commits,
commits with row changes and refusals per name. An update or an emitted event counts as a change.
The [gameplay list](cases/gameplay.txt) covers player actions, the eight Host entry points and
the timers and session transitions exercised by synthetic play.

## The reads

`reads` is no comparison. It plays [a crowd](src/crowd.rs) and [single actions](src/actions.rs) with the native
rules alone and [counts their reads](src/reads.rs). It builds them without the self-checks of the fixture build,
which read many rows a second time. The scratch copy of the bindings marks each read that reaches the Host. A
fixture reducer opens each World Session with the proof of a client, and the messages of a client follow.

## Recording format

Each line is a `v1` object with `input` and `observed`. A final `end` object gives the number of steps.
A call contains the reducer name, sender as four little-endian words, connection ID (zero for none),
clock in microseconds since the Unix epoch, seed and BSATN arguments. SpacetimeDB 2.14 seeds the
random stream from the clock. A different seed fails the replay. Fixture inserts carry the table
accessor and BSATN row, and so do the rows that the Host deletes. Restarts list the live tables. A call
with `undo` fails after its last write.

Each outcome records the exact error or null, ordered effects (operation, table or index, BSATN
bytes), generated IDs, committed insertions and deletions per table, and packet IDs in delivery
order per connection. Packet rows contain the recipient and payload. Scheduled table changes arm
and cancel timers. Effects include attempted writes and random draws even on rollback. Native rules
keep rows between calls, so a recording leaves out the reads of game calls. The fixture reducers
(`replay_*`) record every read. The native build also compares each held row with a fresh read.
Each step also compares the two stores, sequence state and Character index. The first failure
identifies the case and call, then the affected effect, table and column or connection and packet.

## Ordering

There are two exceptions. Native rules keep the rows of a live table in an order of their own. So the
checker sorts the rows that a commit changed there, and the rows of a snapshot. This does not hold for
event tables. Native rules also keep the Grants of `game_aoi_grant` in
[sorted lists](../../docs/architecture.md#the-sight-lists) and write no rows. So the checker leaves out
the writes to this table. It compares the ids that the rules take for it, and all its rows after each commit.

The checker preserves the order of fixture scans, hash iteration, writes, events, packets, IDs and
draws. The Host's Router orders packets by ID for each connection. We compare the original packet rows
too. Table names and independent connections are map keys. Choosing the next synthetic timer happens
before recording its input.

## Host interface

The [driver](src/native.rs) compiles as a test in the prepared Host checkout. It compares V10
schema bytes before creating tables. Calls go through the Shard writer with recorded arguments,
identity, connection and time. Only recorded timer calls run. The wall clock cannot fire timers.

Saved tables use the open engine transaction. The writer owns live rows, indexes and undo.
A scratch hook observes the combined committed changes before routing. A call that saves nothing and
changes no timer ends without a commit, as in a Host without a subscription. Each step scans both
stores, verifies that the engine has no live rows, and checks the Character index and sequences.
Fixture inserts and restart clears use separate transactions and invalidate remembered state. A row
that the Host deletes ends only what the rules hold of its table.
