# Native rules replay

Run [the replay command](../../docs/testing.md#native-rules-replay) on Linux. It builds the fixture
Module twice from the checkout. The driver invokes the real WASM exports through Wasmtime and calls
the prototype library on a fresh thread for each case. Each build has a separate SpacetimeDB store.
Only the scratch copies of the bindings and Module have tracing and the two waypoint reducers.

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

The remaining probes use the registered argument types and the examples in `samples.json`.
A probe can commit or return an error. Inspect `coverage.tsv` for the counts of calls, commits,
commits with row changes and refusals per name. An update or an emitted event counts as a change.
The [gameplay list](cases/gameplay.txt) covers player actions, the eight Host entry points and
the timers and session transitions exercised by synthetic play.

## Recording format

Each line is a `v1` object with `input` and `observed`. A final `end` object gives the number of steps.
A call contains the reducer name, sender as four little-endian words, connection ID (zero for none),
clock in microseconds since the Unix epoch, seed and BSATN arguments. SpacetimeDB 2.14 seeds the
random stream from the clock. A different seed fails the replay. Fixture inserts carry the table
accessor and BSATN row. Restarts list the live tables.

Each outcome records the exact error or null, ordered effects (operation, table or index, BSATN
bytes), generated IDs, committed insertions and deletions per table, and packet IDs in delivery
order per connection. Packet rows contain the recipient and payload. Scheduled table changes arm
and cancel timers. Effects include reads, attempted writes and random draws even on rollback.
Each step also compares the two stores, sequence state and Character index. The first failure
identifies the case and call, then the affected effect, table and column or connection and packet.

## Ordering

There are no comparison exceptions. The checker preserves the order of scans, hash iteration,
row changes, packets, timer changes, IDs and draws. The Host's Router orders packets by ID for
each connection. We compare the original packet rows too. Table names and independent connections
are map keys. Choosing the next synthetic timer happens before recording its input.

## Host interface

Replace [the native adapter](src/native.rs) and the prototype build when the Host is available.
`Host::load` loads the rules once. `Native::open` creates an empty, isolated writer and checks the
registries. `step` performs one input with a supplied sender, connection and clock, commits or rolls
back, and returns the outcome before routing. `snapshot` exposes all nonempty Module tables by
accessor, sequence rows and Character index reads. Use the same writer until the case ends.
The prototype uses the engine transaction for both saved and live tables. Repeat the comparison
with the Host's live indexes and undo journal before using it as a release check.
