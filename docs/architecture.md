# LyraCore architecture

This page explains what the runtime is and where each responsibility lives. Each claim names the
file that makes it true; where this page and the code disagree, the code wins. Traps and migration
rules are in [danger zones](./danger-zones.md).

## Native host migration

A Realm runs in one Shard, the SpacetimeDB database `lyracore`, unless the Operator splits it into
a Realm Shard and World Shards as [described below](#durable-state-and-extension-points).
Every Shard runs the same Module. Map and Instance identifiers are gameplay partitions inside a
Shard. Request handlers and Relays run in the Module.

The [native Module](../module/src/native/mod.rs) owns SRP proof verification, logon limits,
Sessions, world authentication, connection state, request dispatch and response packets. The Host
supplies fresh cryptographic entropy for each SRP challenge. The [AOI tables](../module/src/aoi.rs)
keep AOI Grants stable through entity, GameObject, Corpse, DynamicObject and stealth changes.
Packet codecs live in the WASM-compatible [protocol crate](../crates/lyracore-protocol/src/lib.rs).

The [host extension](../native-host/src/mod.rs) adds logon and world TCP listeners to SpacetimeDB
standalone. It uses in-process Core connections, with no SDK or WebSocket connection to the Module. One
private reader per Shard takes the output rows of each commit once the commit is durable, and writes them
to that Shard's native clients. The sockets call only the reducers that `WorldReducer` names. They pass
the arguments as BSATN, and only the rules decode them. BSATN has no field names, so the arguments must
match the reducer parameters' order and layout. The Host owns secure random seeds, header ciphers,
framing, socket deadlines and bounded output queues. It applies the grant and revoke instructions the
Module issues; it does not calculate spatial visibility or gameplay Gates.

A publish of native rules ends all World Sessions. A call that still waits then never runs. The Host does not
retry a call. A development reload keeps the sessions, and a waiting call finds its reducer again by name
and signature.

A World Session with a Motion Permit has its movement relayed by the Host
([ADR 0006](./adr/0006-relay-motion-in-the-native-host.md)). The Module withdraws the permit in the
transaction that roots, stuns, polymorphs, kills, seats on a taxi or teleports the Character, or that
sees a Transport flag. Without a permit, or when a Host check fails, movement goes to
`native_world_receive` and the Module relays it. The opcode lists are in
`native-host/src/motion_opcodes.rs`. A newer Coalescible Motion Relay for the same mover supersedes a
queued one, so a slow reader falls behind on motion before it reaches the output limit. Discrete
movement and every other packet always reach the client in order.

`game_native_packet.id` orders delivery instructions within a transaction. A grant's CREATE comes
before the packets delivered through that grant. A revoke removes its recipient before later
packets can use it. Logout clears every delivery permission of the connection before it returns to
Character selection. The Host applies these instructions in order. A failed output reader
closes its native clients, because the Host cannot continue from a missed instruction.

A Handoff marker moves a World Session to another Shard on the same Host. The Host writes the
connection's packets before the marker and drops the rest of the source Shard's output for it. It
attaches the connection to the target Shard under the same connection id and calls
`native_world_adopt`, which builds the World Session from the target's `game_native_handoff` row.
The source Shard sees an ordinary disconnect. A request still in flight to the source Shard may
fail without ending the World Session. A Handoff row waits 30 seconds for its connection. A failed
adoption, a connection that closes before adoption, or the deadline drops the row, unless a
Character Transfer still fences it. A World Shard then reports the World Session closed to the Realm
Shard, which removes its away record. When the socket closes between the marker and the attach, the
target learns it only at the deadline: the Host never attaches the target.

World entry registers the Character as an AOI viewer before self CREATE and replays its grants
after it. A Passenger's Transport is the one grant replayed before self CREATE.
Sessionless Characters stay AOI subjects but allocate no viewer Grants, so Companion populations
create no delivery subscriptions for Characters without native connections.

A request handler returns a Rollback when the request does not commit. `native_world_receive`
writes a Refusal rollback as a `native_reply:` envelope, a JSON list of Module-encoded packets. The
list is empty for a silent Refusal. The failed transaction rolls back. The Host parses the list and
submits its packets to `native_world_reply` on the same connection, which emits the Refusal through
the ordered output stream. For an empty list it makes no second call. The Host does not classify
gameplay errors. A failure rollback returns plain text, and the Host closes the connection.

### Host, listeners and admission

The host extension pins SpacetimeDB in [`prepare-host.py`](../native-host/prepare-host.py), and the
Module uses the same version. A listener whose address environment variable is absent is off.
Tokio accepts the connections, serves logon and checks the world proof. One
[loop](../native-host/src/sockets.rs) then owns all encrypted world sockets and runs each Shard's
[Feed](../native-host/src/feed.rs). Linux epoll reports which sockets can make progress. Writer
replies and commits wake the loop. In one turn the Feed joins ready output for each viewer
in one write. A reply never waits for the next relay pass. A partial write waits for that socket
alone. The same path serves native and WebAssembly rules.

[`desk.rs`](../native-host/src/desk.rs) says which thread runs the loop. The writer of the World Shard
runs it between two calls, so a short request needs no second thread. On a split Realm that is the
writer of the Realm Shard, where players enter first. The thread `world-sockets` takes the loop for a
call that will probably be long, and for any other call that has run for 50 to 100 ms. It keeps the
loop while both together need more than half a core, or while players relay more than 60,000 packets
per second to each other, as in a dense crowd. There a creature round would wait for the end of a relay
pass. After five calm seconds the writer takes the loop back. The Host logs each of these changes. A
log can block, so what the loop logs goes through a queue, and lines get lost while that
is full. With `LYRACORE_WRITER_SOCKETS=0` the loop always stays on `world-sockets`.

The loop checks silence and unfinished frames once a second. During a Shard Stop the Host keeps
the connections open. A player gives others a turn after sixteen frames. Even within a frame,
each turn allows at most 128 read attempts and 128 write attempts. A reset discards pending input.
An orderly half-close lets the Host drain it. All players share the same loop up to the listener
limit in [mod.rs](../native-host/src/mod.rs).
A Feed error closes its Shard's connections. A panic in the loop ends the Host process.

[`limits.rs`](../native-host/src/limits.rs) holds the limits for one Account and one address. The Host
checks them before a request reaches the Module. It reads the next packet of a World Session only after it
has handled the last one, so a wait slows down that client alone and its unread packets stay in the
socket. Movement has its own budget, but keeps its order among the other requests. The third budget counts
the Module's execution time, so it also covers requests that cost more than others. The budgets belong
to the Account, and a new World Session takes them over. That time is elapsed time, so one request costs at
most the whole burst: a wait stays near 8 seconds, below the silence limit, also after the machine
stalled. A logon connection has a small request budget of its own, which writes no log line. The Host
does not limit the connections of loopback, which load tests use.

Admission policy runs in the Module. The Operator calls `native_set_admission_limits`; zero turns a
limit off, and limits persist across restarts. Lowering a limit keeps admitted World Sessions
connected. The World Session keeps its capacity slot until disconnect. On a split Realm, a World
Session away on a World Shard or on its way back keeps its slot, and its return to Character
selection takes the slot back without queueing. A new authenticated connection replaces an older one
for the same Account and joins behind existing waiters. When the older one is away, the new ticket
waits. The Realm Shard then owes the World Shard that holds the older one the end of that
connection (`idc_end_world_session`) and sends it. The World Shard ends only that connection or its
Handoff and reports the World Session closed; when it holds nothing of the connection, it only
accepts the end. It refuses the end of a closed connection whose report still waits for the answer to
a Realm Chat Line or preference write ([below](#world-sessions-and-communication)): that report
follows. The report, or the accepted end, removes the away record and the Login Queue admits the
ticket. The ticket waits at most 90 seconds, and not at all when the away record names a Shard that
is not a Peer Shard. At the bound the Realm Shard drops the away record and admits the ticket. The
bound belongs to the away World Session, not to one ticket: a newer ticket of the Account keeps the
time left.

An owed end lasts past the bound, one row per connection (`game_world_session_owed_end`). It goes
out again every 30 seconds until the World Shard accepts the send it counts, reports the World
Session closed, or leaves the Peer Shards. So a World Shard on an older Module, or a Transfer that
fences the Handoff past the bound, delays the end of the older World Session but does not lose it.

A connection can leave a World Shard and come back to it, so a late message about its earlier
arrival must not end the current one. The Realm Shard stamps each arrival on a World Shard, at
world entry and at each Transfer move, with a new directory clock value
(`game_native_away.arrival`). An owed end names its arrival and the send whose answer counts, and a
move clears that send. An accepted end removes the owed end and the away record of its arrival
only when it answers the counted send. A World Shard reports a World Session closed only when the
connection ends for good there: a connection it has handed to another Shard, whose socket the
Native Host then detaches from it, is not reported. No later arrival can follow a report, so a
report needs no stamp.

Session revocation Gates run before admission and before every authenticated request, including
ignored controls. Only the moves of a held connection, described below, skip the Gate. The one-hour
Session expiry limits new world authentication only. An established World Session continues past
that deadline, and the reaper keeps its Session until the connection closes. Account bans, deleted
Sessions and replacement login proofs still revoke established connections. On a split Realm, the
World Shard that holds an away World Session receives the new Session and revokes that World Session
on its next request.

The Gate reads the Account and Session rows each time it runs, so a change made by SQL revokes as
one made by a reducer does. The Module hashes the world proof only when it authenticates a World
Session and when a Shard adopts one by Handoff; both record what the proof covers
(`game_native_world_connection.proven`), and the Gate compares that with the current rows. The
Gate refuses an authenticated connection with no record.

A client that walks its own Character passes the Gate once. From then on the rules hold its
connection ([`native/walker.rs`](../module/src/native/walker.rs)) with the Character that it moves
and the receiver of its packets, and its next moves read none of these rows. A write to its
connection, to its row in `game_native_player` or to its Motion Permit ends this. A write to any
Account or Session, or a write from outside the rules, ends it for every connection. The next move
then passes the Gate again. Only a World Session with a Motion Permit for its own Character is held,
and none that a teleport holds.

On a split Realm the Gate of the World Shard reads its own copies of the Account and Session. An
Operator bans an Account or deletes a Session by SQL on the Realm Shard, where no reducer sees the
write. So while a World Session is away, the Realm Shard checks every 5 seconds
(`game_away_revocation_check`) the Account and Session of each away World Session. When the
Account is banned or gone, or the Session is gone, it owes the World Shard the end of that World
Session as a replacement does, and the World Shard closes it at once. If that World Shard is no
longer a Peer Shard, the Realm Shard gives the away record up instead. The check reads two rows
per away World Session per pass. It does not run on a single Shard or while no World Session is
away.

An away World Session thus acts for at most 5 seconds and one delivery after the write, unless a
Character Transfer fences it, which delays the end to a later 30-second send. The bound holds once
the check runs: world entry starts it, and so does `debug_repair_after_publish` for World Sessions
that were away at the publish that added it. On a single Shard a World Session stops at its next
request, which a client sends at least with each 30-second ping.

A split Realm does not catch an SQL write on the Realm Shard that changes a Session key or
identity, or an Account's identity or name, without a delete. The World Shard keeps its copies
until the next logon proof for the Account sends new ones. No Operator procedure makes such a
write; [ban an Account](./native-operations.md#ban-an-account-or-end-its-session) gives the ones
that are caught.

The local CLI starts this runtime. It builds the Host, publishes the `lyracore` Shard and
provisions Accounts through the Module. Native data lives in `.lyracore/native-data`. See
[local setup](./local-realm.md#the-operator-identity) for process ownership and credential files, and
[the native operations guide](./native-operations.md) for deployment.

### Development reload

`./lyracore dev watch` runs a local Native Host with `LYRACORE_NATIVE_DEV=1`; see
[the workflow](./development-reload.md). The `dev-reload` WASM profile keeps development
assertions and integer overflow checks, which can stop a reducer where a release build would
continue. It is not the release configuration.

The [Host patch](../native-host/dev-reload.patch) holds the Host's contract fixed: a reload may
not change the arguments of a `native_` reducer or anything about a `game_native_` table. Other
changes pass through SpacetimeDB's normal migration check, under the policy that refuses a
change that would disconnect its clients. The prefixes are a naming convention,
not a derived list, so a reducer the Host calls or a table it reads must carry one. Nothing checks
contracts encoded in strings or packet bodies, such as the `native_reply:` envelope. A compatible
update replaces the Module in the running Host; sockets, header ciphers and World Session rows
remain. The watcher does not pause gameplay, restore durable data or make changed gameplay
semantics compatible with existing state. An HTTP failure can leave the outcome unknown, and the
watcher reports it instead of claiming a rollback. Host changes still need a restart.

A reload costs a Module build, then a publish. One `rustc` run over the whole Module crate takes
about 18 s on a four-core laptop, and most of it is work rustc repeats for the crate however small
the edit is. So the watcher builds the Module once as a library and, when an edit changes only
function bodies, compiles those functions in a second crate and sends them to the Host as a patch:
a small WASM that imports the memory, the function table and the stack pointer of the installed
Module. The Host loads it into every instance of that Module
([`dev-reload-patch.patch`](../native-host/dev-reload-patch.patch)) and writes nothing to the
database. Each
function of the Module crate starts by reading a redirect word and calls the function in that
table slot when a patch has set it. The check costs a load and a branch on each call, in
development builds only. The watcher lays the patch out itself from the symbol table of the last
whole build, because the linker reads the whole library again for every link. Such a reload takes
about half a second. The Host refuses a patch under which the Module would declare anything
other than the installed Module does: its tables, reducers, types and the rest of its definition.
A patch is held in memory, and a whole publish ends it. Any other edit builds the library again and publishes it. The
[command reference](https://github.com/LyraCoreProject/lyracore-cli/blob/main/docs/commands.md#patched-functions)
says which edits patch and what the public copy of the source changes.

A whole publish compiles only the WASM functions that changed, which holds because of these
choices:

- The `dev-reload` profile gives the Module more codegen units than it can fill. With fewer, rustc
  merges units differently on each build, and one edit moves half the functions in the WASM.
- The Host keys its function cache with BLAKE3
  ([`dev-reload-speed.patch`](../native-host/dev-reload-speed.patch)). The cache trusts a key match
  without comparing the function, so the key must resist collisions.
- The Host finds an unchanged function by its WASM bytes
  ([`dev-reload-bodies.patch`](../native-host/dev-reload-bodies.patch)). Cranelift's cache is keyed
  by a function's IR, so every function was translated from WASM on every publish to learn that it
  had not changed; that was 2 of the publish's 6 seconds. A body is reused only where the program
  declares the same types, imports, memories and tables around it and the functions it calls have
  the types they had. `body_cache.rs` in the patch lists what a body depends on and how each is held
  equal.
- The watcher links the Module with a function table that has no maximum. A patch adds table
  entries, and the size of a fixed table is compiled into every indirect call.
- The Host keeps the last compiled Module in memory and on disk uncompressed
  ([`dev_modules.rs`](../native-host/src/dev_modules.rs)). A publish loads its program twice, and
  wasmtime's disk cache compresses and decompresses 200 MB of compiled code for each load.

What is left of a 3 s publish is mostly one thread laying 200,000 compiled functions out in the
compiled Module, which wasmtime does again for every program.

The recovery window and independent snapshots are in [`retention.rs`](../native-host/src/retention.rs),
[`retention.patch`](../native-host/retention.patch) and
[`independent-snapshots.patch`](../native-host/independent-snapshots.patch). The window is not an
archive or a disk limit: recovery still needs one readable retained snapshot and the log after it.
A second request for the same transaction keeps the finished snapshot, because writing it again would
leave only the older one readable for that time.
[`parallel-snapshot-reads.patch`](../native-host/parallel-snapshot-reads.patch) reads the files of a
snapshot on 16 threads, because a disk that has not cached them answers one at a time slowly.
[`volatile-tables.patch`](../native-host/volatile-tables.patch) keeps Volatile Tables out of both and
calls Shard Start before the Host opens a Shard ([ADR 0013](./adr/0013-volatile-tables.md)).
[`shard-stop.patch`](../native-host/shard-stop.patch) and [`stop.rs`](../native-host/src/stop.rs) call
Shard Stop on SIGTERM and SIGINT, before the Host exits.
[`open-shards.patch`](../native-host/open-shards.patch) opens every Shard when the process starts and
keeps the Host up when one of them does not start.
[`mixed-row-encoding.patch`](../native-host/mixed-row-encoding.patch) copies the columns of a fixed
length in one go when the Module reads a row, also when other columns vary in length, as an `Option` or
a string does. The bytes are the same.
[`idle-wakeups.patch`](../native-host/idle-wakeups.patch) lets the Host's own tasks sleep while they
have nothing to do. The clock that times the warning about a long WASM call starts with the first WASM
Module.
[`late-metrics.patch`](../native-host/late-metrics.patch) and
[`recorder.rs`](../native-host/src/recorder.rs) let a call write its numbers into one list. A task adds
them to the metrics once per second, or sooner when 10,000 transactions and changed rows wait. A reader
of `/v1/metrics` adds them first.
[`unsaved-calls.patch`](../native-host/unsaved-calls.patch) and
[`unsaved.rs`](../native-host/src/native/unsaved.rs) end a call of the native rules without a commit, if
it saves no row and no subscription or timer needs its live rows.
[`timer-rollback.patch`](../native-host/timer-rollback.patch) puts a timer in the queue when its
transaction commits, so a call that changes a timer and then fails leaves the timer as it was. It
also numbers the changes in commit order. The end of an older firing then cannot replace a newer entry,
and the end of a newer firing replaces an older one.
Local measurements and their limits are in
[`development-reload-speed.json`](../native-host/results/development-reload-speed.json),
[`development-reload-speed-2026-12.json`](../native-host/results/development-reload-speed-2026-12.json),
[`development-reload-patch-2026-12.json`](../native-host/results/development-reload-patch-2026-12.json) and
[`development-reload-live-patch-2026-12.json`](../native-host/results/development-reload-live-patch-2026-12.json).

### Native protocol coverage

[The native check](../native-host/check.py) runs the logon, world entry and gameplay paths against a
disposable Shard and the real Module; `check.py --list` names them. It does not establish every
gameplay path or real-client presentation. The [verification ladder](./testing.md#verification-ladder)
lists what each check proves.

### Handler rules

Per-handler behaviour is in the handler files under `module/src/native/`. These are the rules its
code does not make obvious at a glance.

**Corpses.** A resurrectable Corpse turns to bones when its owner is revived or after 3 days. As in
vmangos `Map::RemoveCorpses`, the change revokes every Grant of the body and grants the bones afresh
under the same GUID, so each viewer in range gets a DESTROY, then a CREATE with corpse flags `0x05`.
See the [Corpse migration](./danger-zones.md#corpse-aoi-migration) before you publish to a Shard
with existing rows.

**Chat.** Speech queries indexed Character cells independently of AOI Grants, so a yell can reach
300 yards. Chat Refusals that occur before gameplay changes return normally and keep the flood
count; GM command Refusals still roll back.

**Mail.** The item-text query's 32-bit item hint matches owned items and the requested text ID, so
the hint is never compared with a full 64-bit item GUID. The generated request and
[CMaNGOS's reader](https://github.com/cmangos/mangos-classic/blob/master/src/game/Mails/MailHandler.cpp)
leave the following word unnamed; it grants no access to text.

**Teleports and AreaTriggers.** The decoder uses the unpacked acknowledgement GUID in build 5875, as
[CMaNGOS](https://github.com/cmangos/mangos-classic/blob/master/src/game/MotionGenerators/MovementHandler.cpp#L240)
reads it. Until the client acknowledges a same-map teleport, the Module ignores its movement. Other
requests meet their own Gates, because the client asks for its corpse and for the creatures it sees
before it acknowledges, and it asks once. Client AreaTrigger requests allow five yards beyond the
volume because the request can precede the next movement update, as in
[VMaNGOS's range Gate](https://github.com/vmangos/core/blob/development/src/game/Handlers/MiscHandler.cpp#L585-L589).
The same margin applies when asynchronous Instance admission completes. Sessionless crossings and
content geometry use the exact volume.

**Creatures and objects.** Existing DynamicObject rows need the
[DynamicObject cell backfill](./danger-zones.md#dynamicobject-aoi-migration).

**Transports.** Every Character in the open world of a Transport's current map holds its AOI Grant,
and those Grants come before other CREATEs so a Passenger's CREATE can name its Transport. The CREATE
carries the Path Progress as the phase within the current cycle, not as an uptime. The world
database's period can differ from the client's by milliseconds per cycle; a small Path Progress
keeps that error from multiplying over thousands of cycles. As in CMaNGOS, the Module refuses a
Passenger offset beyond 50 yards across or 100 yards up. On a map crossing, each Passenger teleports
with the Transport as CMaNGOS `Transport::TeleportTransport` does: `SMSG_TRANSFER_PENDING` names the
Transport and the old map, and `SMSG_NEW_WORLD` carries the offset instead of a world position.

### Aura Relay

Every `game_aura` write goes through `Aura::insert_from_item`, `Aura::update` or `Aura::delete_row`
in `spell/tables.rs`, and each hands the change to the Aura Relay in `native/aura.rs`.
`aura_relay_architecture_test` checks that only those three functions write `game_aura` and that
each calls the Relay. It cannot see a write behind a macro, or a listed writer that calls the Relay
on one branch and writes on another.

An Aura Relay Scope, `native::aura::relay_scope`, runs a closure. Inside it the Relay records each
unit that changes. When the outermost scope returns, it sends each unit's packets once, from the
unit's final Auras, in the order the units first changed. A write outside every scope relays at
once. The scoped operations are the `relay_scope` call sites. Aura projections stay per write,
except that `shed_auras` refreshes each unit once: a later effect of a cast can read what an
earlier one projected, such as a heal reading the maximum health a Stamina Aura raised.

A scope changes how many packets a client receives, not the state it ends with. An Aura that one
scope applies and removes never reaches the client. vmangos does the same:
`SpellAuraHolder::SetAura` only marks the fields, and the next object update sends the fields as
they then stand, after the spell's own packets. A scope changes the order of packets within one
transaction:

- A cast that is no other scope's inner scope sends its Aura VALUES after the health and death
  VALUES of its effects and before its damage and heal logs.
- A cast inside another scope, such as a spell a proc or a periodic trigger casts, sends its GO
  and logs at once, and its Aura VALUES when the outer scope ends.
- A projection's VALUES, such as the maximum health a Stamina Aura raises, precedes the Aura
  VALUES that explains it.

A scope's Aura VALUES is valid wherever it lands in the delivery order. A viewer that gains the
unit inside the scope receives its CREATE first, with the Auras of that moment, and a viewer that
loses it no longer receives it.

### Passes of a walking viewer

A pass settles the Grants of one viewer, or of one subject. A full pass asks about every unit and
object in the cells around it. A viewer that walks asks about most of them again without need: a step
is a few yards long, and only the pairs near the edge of sight can change. The [code](../module/src/aoi/passes.rs)
leaves out a pair when all of this holds:

- The last pass of the viewer ended as it stood on the ground in its own body, alive, with its own
  camera, and it now walks on from that place in one step of at most 20 yards. The size of its body is
  the same.
- The unit or object has not changed since that pass, or it had a pass of its own since. That pass
  asked every viewer.
- It has not left its part of the map since. Some rules move a unit without a pass of its own. A
  teleport, for example, reads sight before it ends the leg of the Character. The step asks about all
  that left a block near the viewer, wherever they are now, unless a pass of their own came after that.
- Both ends of the step are clearly inside the range of sight, or both are clearly outside. The band
  between the range for a new Grant and the range for a held one counts as neither. If the unit walks a
  leg, this holds for the whole leg.
- For a pair in range, range alone decides. Stealth, ghosts, GM invisibility, traps and world masks
  are asked about every time.

The full pass would find the same answer for such a pair as the pass before it, so its Grant, or the
lack of one, stays.

So a step repairs nothing. If a fault elsewhere leaves a wrong Grant, the Grant stays until one of the
two bodies changes or the viewer has a full pass, for example after a teleport. A full pass at each move
repaired such a Grant one step later.

The scan of the viewer also tells who can see the walker. Sight between two Characters has the same
range in both directions, so a Character whose pair is left out keeps its Grant of the walker too. The
pass of the walker then asks only the viewers near the edge, those that look from elsewhere, and those
whose own last pass is not known. This needs a walker whose rows say nothing new but its place.

Most steps change nothing. The pass then ends after the scan and does not read the Grants of the viewer,
as long as no Transport has changed since the last pass.

The scan reads the lanes of [the compact world](#the-compact-world), where each body has the time of its
last change. Time here is a count of passes. A pass that has asked every viewer clears the time of its
subject. A viewer keeps the time of its own last pass, so a body with a later time is asked about. The
viewer forgets that time after a write to its Grants outside a pass, and after a pass in which another
pass ran. All viewers forget it after an import, an edit by SQL, and a failed call that wrote a Grant.
The next pass is then a full one.

A failed call that wrote no Grant leaves the time of its passes. That is safe for two reasons. A viewer
that the call moved stands elsewhere again, so its next step does not begin where that pass ended. And
the undo gives a later time to every body that it puts back. Fixture builds compare every pass with a
full read (`module/src/aoi/audit.rs`).

A large model can be in range although it stands outside the cells that a full pass reads. Only a pass
of the unit itself shows it there. The scan of the lanes keeps this rule, and a viewer with such a model
takes no short steps.

WASM has no lanes. It scans the held blocks of units and objects with the same rule, and
[`aoi/around.rs`](../module/src/aoi/around.rs) is the one place that chooses.

### The sight lists

A Grant records what the client of a viewer was told, so it cannot be worked out from positions: a unit
in view stays in view a yard longer, and a stealthed unit stays in view once it was found. A lost Grant
would send a CREATE twice or never send the DESTROY.

On the Native Host [`aoi/lists.rs`](../module/src/aoi/lists.rs) is the only home of the Grants. Each
viewer has a list of its Grants in the order of layer and GUID, and each subject has a list of its
viewers in GUID order. `game_aoi_grant` has no rows of its own there. The Host builds them from the lists
for SQL and for a whole reload. WASM keeps the table, and [`aoi/rows.rs`](../module/src/aoi/rows.rs)
reads the same lists from it.

- **Undo.** Each write puts the Grant that stood there before into a journal first. A failed call puts
  them back in reverse order. The lists are sorted, so they also get their old order back.
- **Readers.** A reader shares a list, and a write then changes a copy. A pass can therefore revoke
  Grants while it walks the list that it began with.
- **Reload.** Patched functions keep the lists. A whole reload carries every Grant over as a row.
- **Ids.** The rules take the id of a new Grant from the sequence of the table, as SQL does. They never
  give an id that a row from SQL or from a reload has brought. A list keeps five bytes of an id, and a
  row with a longer one is refused.
- **Pairs.** A viewer has one Grant of a subject. The lists refuse a second one, which SQL could write
  on WASM.
- **Rules** ask the functions of `aoi` and never the table, which gives them no rows there. The
  tripwire `rules_ask_the_sight_code_and_not_the_table_who_sees_whom` checks this.

### The compact world

A row of a unit has 640 bytes, and the rows that one scan needs lie all over the memory. On the Native
Host the rules therefore keep a second form of each unit, GameObject, Corpse and DynamicObject: 64 bytes
for the body, 64 for the leg of a unit, and lanes of eight bodies that a scan compares at once. The
[code](../module/src/compact.rs) follows these rules:

- **The rows stay the record.** Each rule writes rows as before. Nothing but the functions that
  `Table::on_write` calls changes the compact form, so no rule has to name what it changed. An undone
  write to a Volatile Table comes to them as one more write, back to the old row.
- **A saved table names no row when a call is undone.** `game_aura`, `game_gameobject`,
  `game_gameobject_copy` and `game_corpse` are saved tables. A write to them marks the body, and the next
  reader reads its rows again. The copy keeps the bodies that a call marked so, and marks them once more
  when that call is undone.
- **A reader calls `compact::ready` first.** It builds the form from the rows when there is none, and
  reads again what is stale. An import and a write from outside the rules drop the whole form. So does a
  patch of the rules, because the tables drop the watchers of the old code then.
- **A call that ends inside a watcher drops the whole form.** The watchers after it missed the write, so
  the tables drop them all, and the next reader builds the form from the rows.
- **The form is used from the next call on.** When the tables dropped the functions, `ready` registers
  them again. That call can have written before, and nobody would name those rows if it fails. So it
  takes the way through the rows to its end.
- **A body needs a number.** The lanes have room for 1,048,576 bodies in one Shard. With one more, the
  rules drop the form until the next import or edit by SQL, and take the way through the rows.
- **WASM has no such form.** Its tables cannot tell of every write, `ready` returns `false`, and the
  caller takes the way through the rows.

Blocks are 100 yards wide, and each map holds them in a grid. A body stands in the block of its place,
and a unit on a leg in the block of the middle of its leg, together with how far the leg reaches from
there. It does not move in the lanes while it walks, and a scan computes where a straight leg has taken
it. A body that reaches more than 24 yards from its place stands in the wide block of its map, and one
with a sight range of its own in the far block. A scan reads both.

Fixture builds compare each changed body with its rows at the next `ready`. Nobody tells the rules that a
call failed, so the first `ready` of a call compares again all that the last call changed. A small Shard is
compared as a whole then, and one with 51,000 bodies at every 200th call. The same check proves that no
change of place is hidden from the next pass (`module/src/compact/audit.rs`).

### The special word

A move of a Character asks some twenty tables that seldom hold anything about it: a trade, a taxi
flight, a cast, a pet, an open Loot Window. The [special word](../module/src/compact/special.rs) has one
bit for each of these tables. While the bit is not set, `special::ask` leaves the question out.

- **A write makes a bit unsure.** A watcher of the table names the Characters that the row was about
  and is about now. The next question with this bit asks the table itself, so nobody counts rows, and
  an undone write needs no care. A saved table names no row then, and all Characters are unsure.
- **A bit that is not set is certain.** One that is set only means that the question is asked as
  before. The same goes for a unit that is no Character, and for WASM, where no table can tell of a
  write.
- **The Aura bits say more than that there is an Aura.** They are set for an Aura that can stop, hide
  or mount its unit, one that ends on a move, in water, on land or indoors, and one that the Character
  channels (`Aura::answers_moves`). A written Aura is about its unit and its caster.
- **The bit of the Item sets is about what the Character wears.** It is set for one Item of a set that can
  give a passive for the outdoors. A written Item is about its owner.

A question must get nothing for an answer and change nothing when none of its tables holds anything.
Fixture builds ask it all the same, and fail when it does either. A question that starts to read one
more table needs its bit. Each entry also names a row of its table about a Character. A durable test
writes and deletes the row, and fails when the watcher misses one of the two
(`module/src/compact/probe.rs`).

### Held CREATEs

A player who walks sees new units with nearly every step. Most of them look the same to every viewer, and
the same as an hour ago. So the Native Host [holds the finished CREATE](../module/src/compact/held_create.rs)
of such a unit or GameObject: its field mask and values, and the speeds of a unit.

- **Held is what every viewer gets alike.** `Unit::is_same_for_all` in `module/src/native/visibility.rs`
  says which units these are. A pet, a corpse, a trainer, a tapped creature, a Character in a Group or in
  a Duel and a unit that attacks, channels or stands on a transport get a new CREATE for each viewer, as
  in WASM. So does a GameObject of an Instance or one that a spell put there.
- **The sender fills in what no table can tell.** It reads the place of the unit, its movement flags and
  its path from the rows. It asks for each viewer whether a quest activates the GameObject. A unit that
  stepped onto a transport keeps its held CREATE, so the sender asks for that flag too.
- **A write drops the CREATE.** `TABLES` has a watcher for each table that a held CREATE depends on. It
  names the objects that the row was about and is about now, whatever column the write changes. A write to
  a content table drops all, and so does a call that wrote a saved table and was undone.
- **Only a unit row is compared.** A step, a new leg and a regeneration time write the row and change
  nothing in the CREATE. `shows_the_same` lists the fields that do, and a unit test asks for each column.

A CREATE that starts to read one more table needs a watcher, and one more field of a unit needs its place in
`shows_the_same`. Fixture builds build each held CREATE again for its viewer and fail when one byte differs.
A durable test writes and deletes a row for each entry of `TABLES`, as for the special word.

## Durable state and extension points

The Module owns Characters, Accounts, inventory, groups, guilds, Mail and auction state in one
Shard, or in the World Shard of a Realm that has a Realm Shard. Spatial reads use the indexed partition helpers, and AOI uses map, Instance and cell indexes.
Whole-world scans are limited by the Architecture Tests in `crates/lyracore-source-scan/src/tripwires.rs`.
[`schema.md`](./schema.md) maps the tables.

Native connection, cipher and delivery tables are private. The Host connects in process as the
Shard publisher, and WoW clients receive only the packets the Module selects. HTTP access still
requires the Operator Gates; public tables are not a substitute for them.

Shards of one Realm call each other through SpacetimeDB outbox tables, as calls between databases.
Every Shard runs the same Module, so the outbox bindings in `module/src/remote_bindings/peer` come
from the Module's own `idc_` reducers; `scripts/idc-bindings.py` regenerates them. An `idc_`
reducer takes plain arguments and refuses a caller that is not a Peer Shard. A call arrives as a
short connection from the calling Shard, so `client_disconnected` skips Peer Shards. Delivery is
exactly once, and each call waits for disk writes on both sides, so calls carry rare events and
batches, never per-packet traffic.

A Realm can split into a Realm Shard and World Shards on the same Native Host. The Native Host's
logon and world listeners point at the Realm Shard, which keeps logon, Accounts, Sessions and the
Login Queue. `ShardRole::Realm { world }` names its default World Shard. Without any role, a Shard
holds the whole Realm. [Native operations](./native-operations.md) covers that single-Shard setup.
Once a World Shard has explicit map assignments, creation and world entry refuse maps it does
not own. Move existing Characters to their owning World Shard before enabling assignments. A map has one owner, and
reassignment is refused. The Realm Shard has no world import: the Operator gives it
`operator_set_character_start_map` routes from the World Shards' `game_start_position` rows, and a
missing route returns a Character-create Refusal. The World Shard still applies the gameplay rules.

The Character directory (`game_character_directory`) maps a Character guid to its Account and World
Shard. Directory versions retain delete tombstones so late answers cannot restore deleted entries.
The version and owner live apart from Character-owned state. A Transfer changes the owner only
through an update from the current World Shard with a newer revision, and World Shards carry a
directory clock across each Transfer, so late updates cannot undo a round trip.

A Character-list request asks each World Shard named by the Account's directory entries; the Realm
Shard appends the replies into one `SMSG_CHAR_ENUM`. Selection requests are serialized per
connection. A refused or failed enumeration closes the World Session, and a ten-second deadline also
closes it if an answer never arrives. Late replies can update the directory but cannot send a packet
to the departed connection.

The Realm reserves each case-insensitive Character name before it sends creation to a World Shard.
Pending reservations also count toward the Account limit. A confirmed World refusal releases the
reservation; a timeout, connection close or Host restart does not. Confirmed deletion releases the
name, and Transfer keeps it reserved. World Shards accept creation only from their Realm Shard, so
direct Operator and synchronous Package creation on a World Shard cannot bypass reservation.
Asynchronous [Package creation](package-api.md#asynchronous-package-character-creation) requests a
Realm reservation first. A single-Shard Realm keeps synchronous creation.

Each World Shard reports a complete Character profile snapshot before new creation opens, including
an empty World Shard. Conflicting existing names refuse the report and keep creation closed for that
World configuration. A report made during Character Transfer does not establish readiness.

### Peer Calls

Package Character creation, Package guild requests and invitations, Package relocation, a World
Shard's Character profile changes to its Realm Shard, and Mail between Shards travel as Peer Calls
([ADR 0010](adr/0010-peer-call-channel.md)). `native::peer_call` owns their one
outbox, `game_peer_call`. Its receiver, `idc_peer_call(kind, payload, attempt)`, decodes the payload
as that kind's own type and runs the kind's Gates. `attempt` counts earlier failed sends; the
receiver ignores it. The receiver's signature never changes: SpacetimeDB 2.14.0 calls it by a hash
of its parameter names, types and return types, so any change breaks every call between Module
versions. A kind number is never reused. A variant appended to a kind's message enum needs no new
number: an older receiver cannot decode it, so the call is Undelivered and resends until that
Shard is published. Any other change to a kind's layout needs a new number. A payload with bytes
left over does not decode. A message that carries another type as bytes pins that type with its
kind and decodes it as strictly, so a column appended to a table row inside it cannot pass the pin
or be dropped in silence by an older Shard.

Guard and PvP-enabling creature deaths use Peer Call kind 15. The World Shard sends the area,
map, instance, attacking race and time of death to the Realm Shard. The Realm Shard reserves the
area cooldown and sends the warning back only to the requesting World Shard. An undelivered
warning retries while it is at most ten seconds old. Older warnings expire on either leg.

A solo Loot Tag on another World Shard uses Peer Call kind 16. The Shard holding the victim
sends the kill facts and the tagger's reported connection to the Realm Shard. It forwards the
kill to the current holder of that session. Only the matching live session receives the rewards.
A Group still earns its kill near the victim. Undelivered calls retry on either leg.

The sender reads each result as one of three outcomes. Accepted is success. Refused is an error that
the receiver starts with `peer_refusal:`, including a caller that is not a Peer Shard. The rest is
the Gate's reason, which may be a `native_reply:` envelope. Undelivered is any other error: an
unknown kind or undecodable payload, a receiver without `idc_peer_call`, a signature mismatch, a
panic or an exhausted budget. The receiver then committed nothing. SpacetimeDB 2.14.0 reports a
panic as "The instance encountered a fatal error." and an exhausted budget as "Module energy budget
exhausted.", and neither can start with the prefix. A lost delivery never reaches the Module; the
host resends the same message. A call larger than the [Message
Ceiling](danger-zones.md#peer-message-ceiling) is never queued: its sender settles it at once as
Abandoned, with its size as the reason, so a Package relocation of a Character too large to move
aborts and restores the source body. A call a kind would resend when abandoned (a relocation Moved
or Release, a refused creation Complete) cannot be resent, so it logs an error; their payloads are
fixed in size, so none reaches the ceiling.

A call to resend waits in `game_peer_call_retry`, 1 s after its first failure and twice as long
after each later one, up to 30 s. A call is abandoned when a resend falls due after the Operator
removed its target from the Peer Shards, or when the Operator abandons it
([Abandoning a Peer Call](character-transfer.md#abandoning-a-peer-call)). Each kind decides what
Refused, Undelivered and Abandoned do; the rules are in the kind's handler under
`module/src/native/peer_call/`.

A [Mail Parcel](../CONTEXT.md#mail) is never resent to the same Shard: its recipient may have
moved, so the sender keeps the parcel in `game_mail_forward_retry` and routes it again, a World
Shard through its Realm Shard and the Realm Shard by its directory. It waits an eighth of its
Mail's age, at least 1 s and at most 30 s, so a recipient that refuses for minutes costs one
attempt every 30 s on the lane. A parcel is never sent to a Shard that is not a Peer Shard; it
waits instead. The target committed nothing of a call that was not Accepted, so a parcel lands
once. A parcel too large to send stays as Mail on its Shard until it expires, and a parcel waiting
to route that cannot be read or sent is kept and logged every minute, because it holds the Mail's
money and Item ([Mail layout changes](danger-zones.md#mail-layout-changes)).

The result reducer and the retry reducer never fail, because the host deletes a call whose result
reducer fails, and the scheduler deletes a retry row whose reducer fails. A result that cannot
apply any more is logged as an error and settles instead: a request that has already settled keeps
its result, an Escrow that a committed import holds is never aborted, and a stored call this
Module cannot decode resends while Undelivered and otherwise settles with no effect. A refused
Grant reads only the Account id, the first field of the Account's BSATN, so an Account from
another Module version still releases its name.

An outbox table is one ordered lane to each target, with one message in flight, so each call waits
for the round trips of the calls queued ahead of it. No World Session waits on them. Package
relocation calls and Mail Parcels toward a Shard refuse its removal
([Removing a Peer Shard](character-transfer.md#removing-a-peer-shard)).

### Peer Reports

The Realm Shard reports Groups, Group Characters, guilds, guild memberships, Character profiles and
Package guild invitations to its World Shards as Peer Reports ([ADR
0010](adr/0010-peer-call-channel.md) decision 7). `native::peer_call::report` owns the lane and
`native::realm_report` the content. A change marks its keys in `game_peer_report_key`; each report
is built from the oldest marked keys with the state of each as it stands then. The report travels in
`idc_peer_report(kind, payload)`, whose signature is frozen as `idc_peer_call`'s is, and runs
through the same dispatcher and the same Refused and Undelivered rules. Nothing is resent: each
attempt is a new report of the current state, so no report needs abandoning.

Events go first: a report carries keys only with every pending event. A failure halves the cap of
what the failed report carried, and an accepted report doubles it. A panic, an exhausted budget, or a
Refusal other than "caller is not a Peer Shard" blames the report; an outage, a missing receiver or
an older Module blames nothing. A key that fails three times is held, with a growing hold up to 10
minutes, so a key the World Shard can never apply costs one failed report per hold. The Operator
finds held keys with `SELECT * FROM game_peer_report_key WHERE held_until > 0`, and the reason in the
log line that names the key's kind and subject. An event that fails alone three times in a row is
dropped, and an error names it. The caps, hold times and replay batches are in
`native/peer_call/report.rs`.

After fixing a World Shard that failed on many keys, run `operator_report_character_profiles` and
`operator_report_realm_guilds` on the Realm Shard to send them again at once: they mark profiles,
guilds and memberships with no failures or holds. Listing the World Shard again resends every key
the same way.

The report's BSATN is halved, keys before events, until it fits in 1 MiB. In SpacetimeDB 2.14.0 an
IDC message is an HTTP request to the receiving host, whose route keeps axum's 2 MiB body limit; the
host retries a larger message forever without calling the result reducer, so its lane would never
move again. A key that alone exceeds the size is held; an event that does is dropped.

The receivers keep their revision fences. Group revisions equal to the stored one apply, and older
or equal Character, guild, membership and profile revisions do not, so a report built before a
Transfer or a Realm restart cannot undo a newer value. A report that carries a guild membership also
carries that membership's guild. A guild whose id or name belongs to a World Shard's guild from
before its Shard role is skipped and logged; the rest of the report applies.

Group events are edges, not values. The Realm Shard keeps each one in `game_peer_report_group_event`
for 15 s, or a Package invitation for the invitation's 120 s, because `game_group_event` keeps rows
for 1 s only. A report carries only events later than the newest its World Shard accepted, and the
World Shard skips events at or before the newest it applied from that Realm Shard
(`game_peer_report_seen_event`), so a report sent again after its result was lost plays no event
twice. When a cap splits the keys and events of one change across reports, a World Shard can apply a
roster after the events it raised, so a client may see some of the 1,600 answers of a 40-member
ready check before the roster that names their senders.

World Shards report their Characters to the Realm Shard the same way, as `CharacterFacts` values
(`native::fact_report`, kind 5): a Character's Group presence, or its guild facts, with the Package
authority its actions go under for a Package Character. A World Shard keeps the latest unsent value
by value, because a Transfer's source no longer holds the Character when its departure goes out. A
Transfer's departure reports presence alone: it signs nobody off the guild. The Realm Shard checks
that the calling World Shard holds the Character before it stores the facts. Facts that fail this
check, such as a departure that arrives after the Character moved to another World Shard, change
nothing and hold back no other Character: the report is still accepted. Any other error refuses the
report, so the lane isolates that part's key and holds it. Removing the Realm Shard from a World
Shard's Peer Shards drops these rows, and listing it again reports nothing by itself.

### Upgrade Character name reservations

Close gameplay and drain Character selection and Transfers. Publish all Shards, call
`debug_repair_after_publish`, then call `operator_report_character_profiles` on every World Shard.
Before reopening creation, check that `game_character_names_ready` covers the default World,
all map owners and all Instance hosts, and that every live directory guid has its reservation.
Existing names that differ only by case must be reconciled before their report can succeed; this
upgrade does not rename Characters. World reports retry a refused delivery, so inspect the refusal
instead of repeatedly publishing.

Creation stays closed until these reports finish. Never remove a pending reservation just because
its connection or selection deadline expired: its World creation can still commit. All Shards must
run the new revision before new creation opens, and old creation replies and profile outboxes must
drain before this update.

### World Sessions and communication

Login and deletion route by Character guid and Account. Login sends the owning World Shard Account
and Session copies, then hands the World Session over by Handoff. Logout hands it back. The Realm
Shard records which World Shard holds the away World Session, so changed Accounts and Sessions, and
a request to end that World Session, go to that Shard. From `CMSG_PLAYER_LOGIN` until the Handoff,
the Realm Shard refuses further selection requests of that connection, and closes the World Session
if the World Shard does not answer within ten seconds.

A cross-map teleport to a Peer World Shard starts a Character Transfer when the client acknowledges
its world port. The target releases its arrival fence before the source writes the Handoff marker.
A refused import restores the source position and closes the World Session. See
[Character Transfer](character-transfer.md) for the manifest and crash recovery. A Transfer carries
the existing Character-owned manifest, not Shard-owned social or economic state. Casts in progress
are cancelled; melee, threat, AOI Grants, Transport attachment and other omitted transient state do
not survive. Sessionless relocation to an unowned map is refused.

Whispers and `/who` route through the Realm Shard as [Peer Calls](#peer-calls) of the
Communication kind. A World Shard that cannot run its part drops out of a `/who` at once, and one
that has not answered after 15 seconds drops out then. A `/who` lists and counts what the answering
Shards found. A whisper whose target no answering Shard holds gets "no player named", never a
delivery. These are independent World Shard snapshots, not a simultaneous Realm snapshot: a
Character in the Transfer gap may be absent from a query. Delivery repeats the recipient and ignore
Gates on the current World Shard, and a reply cannot reach a different Character or a replacement
connection. No movement updates are sent to the Realm Shard for this feature.

A Realm chat line (party, raid, raid leader, raid warning, guild, officer) and a guild event that
every member gets alike go as [Fan-outs](../CONTEXT.md#chat): one `game_world_fan_out` row per
World Shard that holds a recipient, at most 1,000 recipients a row. That World Shard sends the
packets to each recipient whose World Session is in the world there and, for guild and officer
lines, who does not ignore the speaker.

A recipient crossing World Shards gets a party, raid, guild or officer line once, after it arrives,
as vmangos delivers to every Group or guild member's session:

- The World Shard a Fan-out reaches hands the line back to the Realm Shard (Peer Call kind 9,
  `HandBack`) when that recipient's Transfer is pending there, or when a Transfer released the
  recipient's connection from there in the last 15 seconds (`game_world_released_connection`). It
  skips a recipient whose connection simply ended.
- The Realm Shard sends on only a line it sent to that World Shard for that recipient, from its own
  copy, which it keeps until the line expires 15 seconds after it was spoken, about 8 MB of them at
  most per World Shard. It keeps the handed-back line until the recipient arrives somewhere after
  the line was sent, so it never sends it to a World Shard the recipient has not arrived at since,
  then sends it on as a Fan-out to that one recipient with the line's own sequence number.
- A World Shard whose Handoff for the recipient waits for adoption keeps the line as a [Parked
  Line](../CONTEXT.md#chat), at most 32 lines and 32 KB a Character; past that the lowest sequence
  numbers go. At adoption it sends them in sequence order, with the ignore Gate, so lines that came
  straight and lines that came back arrive in the order spoken.

The Realm Shard takes a line only while its away record names the speaker's connection, Character and
World Shard. The lines use `game_peer_call`. A logout and a closed connection use outboxes of their
own, which can be faster. So a World Shard sends the end of a World Session only after the Realm
Shard answered the last line of that connection (`game_pending_preferences`, which preference writes
use too). Calls to the Realm Shard are answered in the order sent, so that answer covers every
earlier line, and a Character that comes back on another connection does so after them. A logout
right after a line waits for the calls queued ahead of it.

Each line reaches a recipient at most once: each recipient is in one Fan-out, a refused Fan-out
committed nothing, a hand-back is never resent, and a kept or parked line is deleted in the
transaction that sends it on. A handed-back line that reaches the target after adoption goes at
once, after the newer lines sent straight there. The source sends a hand-back and the Transfer's
directory move (Peer Call kind 13) on the same lane, so a hand-back queued before the move reaches
the Realm Shard first. A crossing begun before the publish that added kind 13 still moves on its own
outbox (`game_native_transfer_moved`): its hand-back can trail the move by the source's call-lane
backlog, at most the line's 15 seconds, and a member can hear lines spoken after the move before
older handed-back ones.

Still lost: a line whose Fan-out expires before the recipient's World Shard can send it, which
includes a crossing longer than 15 seconds; a line past the 8 MB or Parked Line caps; a Parked Line
older than a Handoff's 30-second wait; a line for a World Session that ends, as a Transfer that
turns back does; a hand-back the Realm Shard refuses or cannot run; and the lines spoken during a
login, until the World Shard's report of the Character reaches the Realm Shard after adoption
(Feature Ledger, `chat_messages`); and a line still queued when the Realm Shard itself ends the
World Session, for a newer connection of the Account or a revocation, because the accepted end
removes the away record first. Guild events are not kept: vmangos sends them only to a
Character in the world.

A Fan-out is sent again only after its World Shard refused it whole, every 250 ms for at most 15
seconds. One World Shard's Fan-outs arrive in the order sent, but not in order with
`game_world_delivery`, which still carries replies to one Character. Past 1,000 Fan-outs waiting
for one World Shard's results, the Realm Shard drops new lines to it (`game_realm_fan_out_lane`).

Mailboxes stay with their Character on its World Shard; letters cross Shards through the Realm. The
Realm owns Auction Listings, Guild state and the Group and Meeting Stone queues, as the sections
below describe.

Packages compile into the same Module and have its privileges. `module/build.rs` discovers their
source and registry markers. The supported operations and compatibility rules are in
[the Package API](./package-api.md).

### Contacts across World Shards

Contact lists remain Character-owned and travel in the Transfer manifest. The Realm checks each
World Shard's Character report against the current World owner, then distributes private,
versioned Character profiles to its World Shards. Profile revisions are ordered separately from
directory revisions: a newer Character-selection reply must not discard an unseen profile. A delayed
report cannot reverse a directory deletion or replace facts from the current World owner. Deleted
profiles remain as tombstones.

Friend and ignore additions resolve these profiles and apply the Gates in the owning World Shard
transaction. Friend lists and login/logout notifications use the Group presence projections, even
for Characters without a Group. Presence and profiles are asynchronous: a recent change may remain
unseen until its projection arrives, and a Transfer may briefly show a friend offline. World entry
and list requests discard contacts whose deleted profile arrived before a Transfer imported the
list.

### Guilds across World Shards

`native::realm_guild` routes native guild requests and GM creation to the Realm Shard. It checks
Character ownership and the current World Session before applying the guild rules. Guild and
officer chat, and guild events every member gets alike, go as one Fan-out per World Shard. World
Shards report guild presence and ignore lists as private, versioned facts in the Character facts of
their [Peer Reports](#peer-reports). The Realm refuses reports from former Character owners, and old
connections cannot take a replacement connection offline. Invite admission uses the latest accepted
target facts, then delivery repeats the ignore Gate on the recipient's World Shard.

A Transfer's source reports the Character to the Group stream but not to the guild: the stored guild
row stays online, so the departure sends no sign-off and no logout time, and the destination's
online report finds the row unchanged and sends no sign-on and no MOTD. The roster and the invite by
name count a member online while its World Session lives on any World Shard, the rule
[Groups across World Shards](#groups-across-world-shards) gives. When a crossing ends without
arrival, the Realm signs the member off when it drops the away record.

Guild snapshots and individual memberships have separate revision records. A guild snapshot never
implicitly removes its former members: each membership change carries its own revision and a
retained deletion record, so a delayed roster cannot clear a newer membership. Actual Character
deletion reaches the Realm through the Character directory and applies leader succession or disband
there. `operator_report_realm_guilds` replays current guilds and disband records.

No reducer moves guilds, guild petitions or Listings from a World Shard to the Realm, so a
populated single-Shard Realm cannot be split in place
([ADR 0010 decision 11](adr/0010-peer-call-channel.md#11-deletions-that-need-no-design)).
`operator_set_shard_role` refuses a World role to a Shard that holds any of them. A World Shard
that took its role before this refusal and holds local guilds refuses native guild and charter
requests, and skips a projected guild with the id of one of its local guilds.

Guild charters, signatures, renames, offers, declines, founding and emblem purchases also use the
Realm. The World debits copper and creates a purchased charter before queuing its durable request;
`game_guild_transaction` records that request until its result settles. Requests travel as
[Peer Calls](#peer-calls) of the Guild kind. Each transaction step carries an id, and its result
settles only the open row with that id, so a resent Close or Reconcile settles once. Realm refusal,
or a call the Realm could not run, returns a payment's copper and removes a provisional charter;
acceptance keeps the charge. A refused turn-in keeps its charter. Refunds credit only the purse
space available and retry the remaining copper. Cross-map teleport, Transfer, Instance admission on
another Shard, Package relocation and Character deletion refuse while a guild transaction is
pending, reconciliation and closure included, because a retry sent after the Character returns
would carry a stale charter list. Every world entry of a Character that holds a charter compares
its charter item GUIDs with the Realm's petition and closes a petition whose charter is missing. A
charter removed without a closure, for example by an Operator while its owner is offline, leaves its
petition open until the reconciliation after the owner's next guild transaction.

Publish the Realm Module before the World Modules and drain guild outboxes before changing their
private operation encoding.

### Mail across World Shards

The sending World commits postage, attached copper and removal of the attached item with the Mail. A
local recipient receives it in that transaction. Otherwise `native::realm_mail` sends the complete
letter to the Realm as a [Peer Call](#peer-calls) of the Mail kind, and the Realm routes it through
the Character directory. The receiving World requires a resident Character with no Transfer fence,
then commits the Mail, Item Text and Mail Timer together. A destination that refuses or cannot run
the call commits nothing, and the sender retains the letter in a scheduled retry; the Realm
consults the directory again before every attempt. An absent directory entry waits for a profile; a
deletion tombstone returns a Character's letter once, or discards a letter that cannot be returned.

Mail transfers with its recipient; Mail Timers wait behind the Transfer fence and resume after
release or rollback. Transfer carries the Item Text referenced by inventory, Mail and legacy value
rows, allocating new local text ids and rewriting references on arrival. Text ids share the Mail id
space, so importing text consumes an id before future Mail can use it. Do not transfer Characters
carrying Letter Copies to an older Module: a missing text record refuses the delivery or Transfer
rather than dropping the text.

### Groups across World Shards

`native::realm_party` routes native party and raid requests, Realm chat lines (party, raid, raid
leader, raid warning, guild, officer), Meeting Stone requests, the first leg of an Instance reset
and Package Group commands to the Realm Shard as [Peer Calls](#peer-calls) of the Party kind (7),
and only while that Realm Shard is a Peer Shard; otherwise the World Session hears at once that the
request is unavailable. None is resent: a resent command could overtake a later one, such as an
invite after a kick. Calls from one World Shard keep their order. The Realm checks
the requesting Account, Character, connection and source against its directory and away record,
applies the Group rules and sends versioned Group projections to its World Shards. Per-Character
membership revisions survive Transfer, including tombstones after departure, so a late Group
snapshot cannot undo a newer membership. Each loot roll records its Group, so a late disband cannot
settle a new Group's rolls. Membership itself does not move in the Transfer manifest; a projection
restores it after Character import. Presence reaches the Realm Shard as Character facts in a World
Shard's [Peer Reports](#peer-reports). Group events are delivered only to their original
connection.

During a Transfer the source reports the Character online without Member Stats. The destination
refreshes the stats when its client enters the world. An invitation remains pending for the same
session until answered or cancelled. Logout clears incoming and solo outgoing invitations.
The Character directory moves in between the two reports, so the source's report goes stale. The Realm Shard counts a Character online while its World Session
lives on a World Shard other than the one that reported it offline. Group invites, invites by name,
promotion to leader, the inviter check when an invite is accepted, Meeting Stone Seekers and
Instance resets use this rule. The move republishes the Character, and the Realm sends World
Shards a stale report with the rule applied:

- While the moved World Session lives, the copy is online at the revision of the Character's
  directory version. The copy has no Member Stats, so party frames show the member as loading.
- While a newer World Session of the Character exists, the Realm sends the stale report unchanged,
  and World Shards keep their copy until that session reports.
- While no World Session of the Character exists, the copy is offline at that revision plus one. A
  new World Session reports its profile, which advances the directory version, before it reports
  presence, so its presence is newer than that copy.

A presence report that the owner computed before a later directory change of its own can arrive
after a copy at that change's revision; World Shards then keep the copy until the owner's next
report. Package Characters have no World Session and keep their reports.

Shard-local Group mutations are refused when a World Shard has a Realm Shard. Sessionless Group
actions are not supported in this topology. An existing multi-Shard Realm requires migration of its
Group state; there is no automatic Group migration.

Dungeon admission uses this Realm-owned membership and durable Instance Placements across the
configured Instance Shards. See
[Instance lifecycle](instance-lifecycle.md#dedicated-instance-shard) for admission, return and reaping.

### Meeting Stones across World Shards

The World checks a physical Meeting Stone against its resident Character and GameObject.
The stone's level range is advisory. An innkeeper's script can supply the dungeon area directly
through command 36. Both paths send JOIN through the same ordered command stream as Group
requests. LEAVE and INFO use the same stream, so they cannot overtake that connection's JOIN.

The Realm owns `game_meeting_stone_seeker` and `game_meeting_stone_party`. Converting a queued
party to a raid keeps its group ID and queue entry. A raid cannot start a new search. The
scheduled reducer reads only due parties through the reminder index and advances their deadlines
in the same transaction that sends the reminders.

Existing groups fill from their own area and faction. Only the lowest-GUID solo Seeker in the
Realm can start a new group. If that Seeker leaves, the next five-second reminder tick checks
the solo index and retries the new leader's area when it has enough candidates.

Party INFO reports the queued area. Solo INFO returns area 0 and status 5 and leaves an active
entry intact. The pinned reference's `LFGQueue::RestoreOfflinePlayer` looks up an offline entry,
but no code populates `m_offlinePlayers`. LyraCore needs no second queue for that reply. A solo Seeker
remains queued through Transfer in the same World Session. Returning to Character selection,
disconnecting or replacing the World Session removes the entry. Drain single-Shard queues
before splitting that topology.

### Auctions across World Shards

`native::realm_auction` sends admitted requests to the Realm as [Peer Calls](#peer-calls) of the
Auction kind, and the Realm answers with one. The Realm owns Listings, standing bids, receipts and
expiry; no Listing projection can become a second bid authority. The Realm needs the same item
catalogue as the Worlds.

A World removes the listed item and debits the deposit, or reserves a bid's full offer, in the
transaction that queues the request. A request that is Refused or Undelivered committed nothing on
the Realm, so the World refunds it and replays the Refusal; it is never resent. An outstanding call
is not permission to refund or repeat the operation. The Realm's answer is resent until it lands,
on Refused as well as Undelivered, because the Realm has committed what it reports; the World
applies an answer only to its open transaction, so a duplicate changes nothing. A page of a browse,
owner or bidder list commits nothing on either Shard and is not resent. A World Session has one list
request in flight, as vmangos allows one per session (`ReceivedAHListRequest`).

Cancellation first asks the Realm for the Auction Cut. The World debits that quote and sends the
Cancellation, and the Realm checks the current cut again before committing. If a new bid changed the
cut, the Cancellation refuses and refunds the quoted amount.

`game_auction_transaction` retains each World payment until the outcome and refund settle; Transfer,
cross-map teleport and Character deletion refuse while it remains. Every transaction ends either
settled by its answer or refunded by its request's failure, never both and never neither, unless
the Realm's database is lost while an auction call to or from it is unsettled
([a stranded auction transaction](danger-zones.md#a-stranded-auction-transaction)). The Realm
settles outstanding listings even after a seller or standing bidder is deleted. Only surviving participants receive mail.

Before sending Character deletion to its World, the Realm records `game_auction_deletion` and
refuses later Auction requests for that Character, which closes the ordering gap between the
selection and Auction delivery streams. Only the matching World result or confirmed request rollback
clears it. A World Shard that took its role before `operator_set_shard_role` refused a Shard with
Listings, and still holds local Listings, refuses Auction requests.

### Honor across World Shards

The default World Shard opens the weekly pass using its honor settings. The Realm Shard requests
scores from every configured World Shard by Peer Call 63, ranks each team in one pool and returns
awards to the Worlds that submitted the scores. Each World waits for Transfers in progress and
holds new departures of participating Characters until its awards arrive. The Character's
`game_character_honor` row stays on its World and crosses in the Transfer manifest.
[Honor](schema.md#honor-modulesrchonor) gives the pass and what keeps a Character from being closed
twice.

