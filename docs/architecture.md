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
standalone. It uses in-process Core connections and one private output subscription per Shard, shared by
that Shard's native clients, with no SDK or WebSocket connection to the Module. It passes native reducer arguments as
BSATN. BSATN has no field names and the reducer call does not check for trailing bytes, so the
Host's arguments must match the reducer parameters' order and layout. The Host owns secure random
seeds, header ciphers, framing, socket deadlines and bounded output queues. It applies the grant and
revoke instructions the Module issues; it does not calculate spatial visibility or gameplay Gates.

If a Module replacement closes the selected Module before dispatch, the Host retries that
unexecuted request once against the current Module. It does not retry failed reducer outcomes or
requests whose outcome is unknown.

A World Session with a Motion Permit has its movement relayed by the Host
([ADR 0006](./adr/0006-relay-motion-in-the-native-host.md)). The Module holds the permit while the
Character moves freely on foot and withdraws it in the transaction that roots, stuns, polymorphs,
kills, seats on a taxi or teleports the Character, or that sees a Transport flag. The Host checks
that a movement message is well formed, on foot and newer than the last one, then sends it straight
to the mover's AOI Grant holders, sending heartbeats to observers beyond 40 and 80 yards only every
second and fourth time. It forwards all movement except heartbeats, and one heartbeat sample a
second or after 4 yards, to `native_world_motion`, which applies it without a Module relay. Without
a permit, or when a check fails, movement goes to `native_world_receive`, and the Module relays
each one in the transaction that applies it. The shared opcode lists are in
`native-host/src/motion_opcodes.rs`.

Output a connection has not taken yet waits in one queue, and the Host writes all of it at once, in
64 KiB chunks with a 2-second deadline each. Host relays wake writers every 20 ms. A newer
Coalescible Motion Relay for the same mover supersedes a queued one and returns its bytes to the
connection's 2 MiB output limit, so a slow reader falls behind on motion before it reaches the
limit. Discrete movement and every other packet always reach the client in order. Output after a
close is not sent.

`game_native_packet.id` orders delivery instructions within a transaction. A grant's CREATE comes
before the packets delivered through that grant. A revoke removes its recipient before later
packets can use it. Logout clears every delivery permission of the connection before it returns to
Character selection. The Host applies these instructions in order. A failed output subscription
closes its native clients, because the Host cannot continue from a missed instruction.

The first attach to a Shard creates its output subscription, and the next attach after a failure
replaces it. Only attaches to that Shard wait while it is created, and an attach that stops waiting
does not stop the creation. A creation that fails or takes more than 10 seconds leaves no output
subscription behind. A new connection that has not attached to its Shard within 10 seconds closes.
Its Core client, if it had begun to connect, finishes connecting once the Module answers and then
disconnects. The connection keeps its listener slot until then.

A Handoff marker moves a World Session to another Shard on the same Host. The Host writes the
connection's packets before the marker and drops the rest of the source Shard's output for it. It
attaches the connection to the target Shard under the same connection id and calls
`native_world_adopt`, which builds the World Session from the target's `game_native_handoff` row.
The source Shard sees an ordinary disconnect. A request still in flight to the source Shard may
fail without ending the World Session. Handoff moves a World Session at Character selection or
after a committed Character Transfer. A Handoff row waits 30 seconds for its connection: a row for
world entry or for the return to Character selection from when it is written, a Transfer Handoff
from the Transfer release, when its fence lifts and the source writes the marker. A failed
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

The host extension pins SpacetimeDB 2.14.0 at `7c3ee551755dc0152d9e0b0d5241fff939d3eda0`
([`prepare-host.py`](../native-host/prepare-host.py)). The Module uses the same version. The listeners read `LYRACORE_NATIVE_LOGON_ADDR`,
`LYRACORE_NATIVE_WORLD_ADDR` and `LYRACORE_NATIVE_DATABASE`; a listener whose address is absent is
off.

The Host counts completed reads and writes as socket activity, and Login Queue position updates
keep waiting clients connected. Idle sockets and incomplete world frames time out after 90 seconds.
The handshake has a 10-second deadline and each write a 2-second deadline. Accept errors retry with
backoff from 100 ms up to two seconds. Each listener holds at most 4,096 connections and closes
further sockets at once.

Admission policy runs in the Module. The Operator calls `native_set_admission_limits` with maximum
World Sessions, maximum concurrent entries and admissions per second. Zero turns a limit off.
Limits default to zero and persist across restarts. Lowering a limit keeps admitted World Sessions
connected. The Login Queue sends a position on arrival, updates waiting positions every second and
admits tickets in order. A finished world entry releases its entry slot; an unfinished entry
releases it after 20 seconds. The World Session keeps its capacity slot until disconnect. On a
split Realm, a World Session away on a World Shard or on its way back keeps its slot, and its return
to Character selection takes the slot back without queueing. A new authenticated connection replaces
an older one for the same Account and joins behind existing waiters. When the older one is away, the
new ticket waits. The Realm Shard then owes the World Shard that holds the older one the end of that
connection (`idc_end_world_session`) and sends it. The World Shard ends only that connection
or its Handoff and reports the World Session closed. When it holds nothing of the connection,
including a connection it has handed to another Shard, it only accepts the end. The report, or the
accepted end, removes the away record and the Login Queue admits the ticket. The ticket waits at most 90
seconds, and not at all when the away record names a Shard that is not a Peer Shard. At the bound
the Realm Shard drops the away record and admits the ticket. The bound belongs to the away World
Session, not to one ticket: a newer ticket of the Account keeps the time left, and a bound that
passes while no ticket waits leaves the away record.

An owed end lasts past the bound, one row per connection (`game_world_session_owed_end`). Every 30
seconds it goes out again, unless an earlier send still waits for its answer, until the World Shard
accepts the send it counts, reports the World Session closed, or leaves the Peer Shards. A Character Transfer of
that World Session moves it to the target World Shard, which receives it at the next send, after
the Transfer release. A newer World Session that enters another World Shard owes the end of the older one the same
way. Account and Session changes go to every World Shard that holds an away World Session of the
Account or is owed an end for one. So a World Shard on an older Module, or a Transfer that fences
the Handoff past the bound, delays the end of the older World Session but does not lose it.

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
ignored controls. The one-hour Session expiry limits new world authentication only. An established
World Session continues past that deadline, and the reaper keeps its Session until the connection
closes. Account bans, deleted Sessions and replacement login proofs still revoke established
connections. On a split Realm, the World Shard that holds an away World Session receives the new
Session and revokes that World Session on its next request.

The Gate reads the Account and Session rows on every request, so a change made by SQL revokes as
one made by a reducer does. The Module hashes the world proof only when it authenticates a World
Session and when a Shard adopts one by Handoff. Both record the Account name and Session key the
proof covers (`game_native_world_connection.proven`), and every request compares them with the
current rows instead of hashing again. The Gate refuses an authenticated connection with no record.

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
[local setup](./quickstart.md#3-start-the-realm) for process ownership and credential files, and
[the native operations guide](./native-operations.md) for deployment.

### Development reload

`./lyracore dev watch` runs a local Native Host with `LYRACORE_NATIVE_DEV=1`. It watches Module
source and builds the `dev-reload` WASM profile incrementally. Dependencies use optimization level
1, the Module level 0, and build scripts and procedural macros level 3. Watch asks Cargo only for
the WASM library, with debug information off. The Host uses Cranelift without optimization and
keeps fuel metering and epoch interruption. These settings shorten development builds; they are not
the release configuration. The profile keeps development assertions and integer overflow checks,
which can stop a reducer where a release build would continue.

The development engines share a bounded in-memory Cranelift function cache, so unchanged functions
can reuse machine code across WASM files. Keys and records use at most 256 MiB plus bookkeeping.
The oldest entries go first when it is full. The cache disappears when the Host stops, and normal
Hosts do not enable it. It uses Wasmtime 39's experimental incremental compiler cache. Local
measurements and their limits are in
[`development-reload-speed.json`](../native-host/results/development-reload-speed.json).

The [Host patch](../native-host/dev-reload.patch) checks the complete normalized Module definition
when it plans an update and again when it applies it. It compares the definition version and its
BSATN encoding, including reducer arguments and private tables, so it refuses additions that
SpacetimeDB's normal migration check permits. Type ordering changes can also need a planned update.
The normal check does not protect the Host's binary argument and delivery types, and nothing checks
contracts encoded in strings or packet bodies, such as the `native_reply:` envelope. Watch sends one
authenticated PUT to the loopback Host with compatible migration policy and `clear=false`. The Host
checks compatibility before replacement and confirms the checked program hash inside the
transaction.

During Development reload the Host keeps a recovery window through
[`retention.rs`](../native-host/src/retention.rs) and the
[persistence patch](../native-host/retention.patch). A log segment rotates after a write reaches
256 MiB, so a segment can exceed that by one transaction. Rotation requests a snapshot. Cleanup waits
until the snapshot's transaction is durable, then verifies the two newest completed snapshots
within that boundary: contents, identity, replica and offset. It persists their directory entries
before it removes older snapshots. It removes only a closed log prefix that ends before the first
transaction the older retained snapshot needs, and updates the open log's offset list under its
write lock. Each segment deletion reaches disk before the next one starts.

Development reload turns off background snapshot and log compression, so compression cannot
recreate a file after cleanup deletes it. The [snapshot patch](../native-host/independent-snapshots.patch)
gives each completed snapshot its own object files, copied after the committed-state lock is
released and before the snapshot is available for recovery. Damage to one snapshot cannot reach the
other through a hard link. Snapshot creation stays serial. Normal Hosts keep upstream compression
and history behaviour. A cleanup failure stops that pass and logs a warning. The window is not an
archive or a disk limit: recovery still needs one readable retained snapshot and the log after it.
On ext4 and similar filesystems, independent snapshots cost extra disk and writes; Linux
filesystems with copy-on-write cloning share storage until a file changes. On macOS the Host writes
full copies, even on APFS. A failed snapshot can leave an incomplete directory, and cleanup leaves
incomplete and invalid snapshots in place.

A compatible update replaces the Module in the running Host. Sockets, header ciphers and World
Session rows remain. A Rust build failure sends no update. A malformed WASM or a changed definition
fails before replacement. An HTTP failure can leave the outcome unknown, and the watcher reports
the failure instead of claiming a rollback. The watcher does not pause gameplay, restore durable
data or make changed gameplay semantics compatible with existing state.

Host changes still need a restart, and schema changes need a planned update. See
[the workflow](./quickstart.md#development-reload) for startup and failure handling.

### Native protocol coverage

The native protocol check covers SRP logon, world proof authentication, Character creation,
enumeration and deletion, world entry, player motion, entity CREATE/VALUES/DESTROY, stealth visibility,
melee stance and damage messages, spell casts and interruptions, delayed spell damage, combo points,
Aura timers,
pet commands, action bars, Hunter pet rename, care and progression updates,
inventory gains, swaps and equipment, permanent enchants on items and worn gear,
quest acceptance, credit, rewards, the next quest in a chain,
expiry and abandonment,
vendor purchases, partial sales and buyback, bank access and storage, training, spellbook and skill
notifications, talent learning and reset, gossip menus and home binding, taxi discovery, fares,
flight splines and landing, XP and level-up notifications, exploration and rest updates, reputation
and watched factions, Loot Tags, corpse loot, local Loot Rolls and group money shares,
object queries, control receipts, unavailable-service replies, same-map teleports and map changes,
release and reclaim, resurrection offers, Soulstone, spirit-healer interaction, corpse decay,
zone weather, breath and fatigue timers, drowning and exhaustion, Speech, whispers, away status,
Realm Chat Lines, flood limits, Chat Channel operations, friends and ignores,
friend presence notifications, `/who`,
party and raid requests, rosters, target icons, ready checks, minimap pings, random rolls and member stats,
guild creation, membership, settings, rosters, presence, charters, petitions and emblem purchases,
trade proposals, offers, acceptance and item and copper exchanges,
duel requests, countdowns, boundaries, completion and winner announcements,
Meeting Stone admission, queues, Stone Adds, reminders and party rosters,
mailbox access, delivery, COD payment, returns, private text and Letter Copies,
auction browsing, listings, bids, buyouts, cancellation, expiry and private notices,
AreaTrigger exploration and dungeon entry, creature movement and facing splines,
GameObject changes, encounter equipment, ground-effect visuals and Instance-removal notices,
Transport creation, template queries, boarding, Passenger carriage, late observers and leaving,
Transport map crossings with their Passengers' loading screens and arrival aboard,
Addon bridge requests and local Companion command admission,
logout and replacement of a World Session.

[The native check](../native-host/check.py) runs these paths against a disposable Shard and the
real Module. It also checks rollback after partial Character creation, stale Session keys, logon
limits, menu changes between display and selection, ordered taxi takeoff, stale teleport
acknowledgements, recovery after connection loss during loading, and failed crafts that send no
inventory notifications. Crafts plan reagent consumption and every product before they commit
inventory changes; a triggered inventory change invalidates that plan. The check does not
establish every gameplay path or real-client presentation. The
[verification ladder](./testing.md#verification-ladder) lists what each check proves.

### Handler rules

These are the rules each handler applies that its code does not make obvious at a glance.

**Corpses.** Corpse AOI uses map, Instance and cell indexes. A resurrectable Corpse turns to bones
when its owner is revived or after 3 days, and bones last 60 minutes. As in vmangos
`Map::RemoveCorpses`, the change revokes every Grant of the body and grants the bones afresh under
the same GUID, so each viewer in range gets a DESTROY, then a CREATE with corpse flags `0x05`.
A resurrectable Corpse's CREATE carries its owner's guild, worn items and hidden helm and cloak as
they stood at release; bones keep only the guild.
Reclaim selects the Actor's own Corpse and checks distance, map, Instance, ghost state and the
remaining delay. Resurrection offers and self-resurrection fields go only to the owner. The
spirit-healer handler checks the selected NPC and interaction range. See the [Corpse
migration](./danger-zones.md#corpse-aoi-migration) before you publish to a Shard with existing rows.

**Environment.** Weather delivery uses the Module's terrain-derived zone and an index of native
connections in that zone. Entry sends the current weather; later changes reach only that zone.
Client zone claims do not change this state. Breath and fatigue notifications go only to the
owner. Death, godmode and world removal clear the breath timer through the WorldEntity lifecycle.
The 1-second environmental tick ends the fatigue timer for godmode and for a dead Character that
has not released.

**Chat.** The [chat handler](../module/src/native/chat.rs) resolves whisper targets, reads ignore
and away state, and selects Speech recipients. Speech queries indexed Character cells
independently of AOI Grants, so a yell can reach 300 yards. Zone-wide creature messages use the
zone index and check map and Instance. Realm Chat Lines use the group, guild and channel Gates,
with ignore checks at delivery. The [channel handler](../module/src/native/channel.rs) resolves
named targets and sends notices. Channel membership survives map changes and ends on logout or
connection loss; a departing owner hands ownership to a remaining member. The
[social handler](../module/src/native/social.rs) reads contacts and current presence, and friend
notifications use the contact target index. `/who` lists Characters in the world through the shared
protocol filters. Its one-second limit and the flood limits belong to the connection and survive
Character logout. Chat Refusals that occur before gameplay changes return normally and keep the
flood count; GM command Refusals still roll back. System messages emitted during world entry replay
after the connection joins.

**Groups.** The [party handler](../module/src/native/party.rs) resolves names, applies the Module's
group rules and sends group events to members. Invites check presence and faction. Companions
answer invites through their consent Gate. Roster updates include current presence, and world
entry restores the roster and target icons. Ready checks, minimap pings and random rolls each have
a one-second limit on the connection. The [member-stat handler](../module/src/native/member_stats.rs)
answers full requests only for group members. A five-second scheduled update per grouped connection
sends deltas for members outside AOI. Private snapshots keep the prior Aura and pet fields so
removals clear the client. Loading members keep their previous snapshot, and full requests report
that they are loading. Logout and group destruction delete the connection's scheduled updates.

**Guilds.** The [guild handler](../module/src/native/guild.rs) takes Actor facts and an invitee
lookup, applies membership and rank permissions, and returns the direct reply. Its caller owns
authentication, invitee Gates and rollback on error. Guild events emit in the mutation transaction.
Rosters show loading Characters as online and filter officer notes by the recipient's rank. Membership changes update guild ID and rank
through AOI. Login sends the MOTD to the Character and sign-on to other members; map changes
announce no sign-off. [Charter and emblem purchases](../module/src/native/petition.rs) commit
copper, items, guild state and notifications in one transaction. Petition signatures use the actual
Account and Character facts. Turn-in creates the Guild and removes its charter and signatures
atomically. World entry restores charter petition fields and removes inert charters.

**Trade and duels.** The [trade handler](../module/src/native/trade.rs) applies requests to the
Trade Session. Offer and status events select the two recipients in the same transaction, and
exchanges commit items, copper and client notifications together. Death, logout, map changes and
Instance changes cancel trading; cancellation reaches the departing Character before map loading
clears delivery. The [duel handler](../module/src/native/duel.rs) sends the flag and duel state to
its participants, and scheduled Duel transitions emit packets in the same transaction. Completion
clears both participants' arbiter and team fields, then removes the flag. A winner announcement
also reaches Characters in nearby AOI cells on the same map and Instance.

**Meeting Stones.** The [meeting-stone handler](../module/src/native/meeting_stone.rs) checks the
GameObject, partition, distance, taxi state and level on the Character’s World. On a single Shard,
admission and queue changes share one transaction. Across World Shards, the Realm owns the Queue
and Stone Adds as described below. Logout removes solo Seekers.

**Mail.** The [mail handler](../module/src/native/mail.rs) checks the mailbox, resolves the
recipient and applies the send, take, return or Letter Copy in one transaction, without Escrow.
Delivery timers send arrival notices to the recipient's World Session. Mail bodies require the
recipient or possession of the matching Plain Letter. The shared codec bounds inbox replies by both
the 50-letter limit and the WoW frame size. The item-text query's 32-bit item hint matches owned
items and the requested text ID, so the hint is never compared with a full 64-bit item GUID. The
generated request and [CMaNGOS's reader](https://github.com/cmangos/mangos-classic/blob/master/src/game/Mails/MailHandler.cpp)
leave the following word unnamed; it grants no access to text.

**Pets.** The [pet handler](../module/src/native/pet.rs) applies Hunter pet rename Gates. Pet CREATE
sends the owner's summon link and action bar, and removing that AOI Grant clears both. Hunter pet
state changes send name-cache fields through AOI, and care and progression fields only to the owner
while its Grant holds. Grant replay restores the same recipient-specific fields.

**Auctions.** The [auction handler](../module/src/native/auction.rs) checks the actual auctioneer
and Character before browsing or changing a Listing. On a single Shard, Listing, bidding and
Cancellation commit purse changes, items, Auction Mail and recipient notices in one transaction.
Across World Shards, the Realm owns Listings and decisions; World payments settle as described below. A listing receipt supports a
repeated sell request and keeps the snapshot for expiry. Buyouts require the full offer to be
affordable but debit only the accepted price. Owner and bidder pages use their Character indexes.
Browse filters and usable-item checks run in the Module. Notices go only to their named recipient,
including scheduled expiry notices.

**Teleports and AreaTriggers.** The [teleport state](../module/src/native/teleport.rs) belongs to the
Module. Near teleports require the current counter and mover GUID before movement and gameplay
requests resume. Map changes clear delivery permissions before they remove the live Character. The
world-port acknowledgement rebuilds the Character and sends self CREATE before AOI replays.
Connection loss during loading marks the Character offline and keeps its destination for the next
login. The decoder uses the unpacked acknowledgement GUID in build 5875, as
[CMaNGOS](https://github.com/cmangos/mangos-classic/blob/master/src/game/MotionGenerators/MovementHandler.cpp#L240)
reads it. AreaTrigger requests check the Actor's map and position against the imported sphere or
rotated box before exploration credit or teleport. Client requests allow five yards beyond the
volume because the request can precede the next movement update, as in
[VMaNGOS's range Gate](https://github.com/vmangos/core/blob/development/src/game/Handlers/MiscHandler.cpp#L585-L589).
The same margin applies when asynchronous Instance admission completes. Sessionless crossings and
content geometry use the exact volume. Dungeon entry resolves party ownership and
Character bindings. Separate Instances keep separate AOI Grants, even on the same map.

**Creatures and objects.** The [creature movement handler](../module/src/native/creature.rs) sends
spline changes through AOI. Curved movement stores its complete path before delivery. A late
viewer receives CREATE, then the remaining path and duration with the original spline ID. Completed
legs and stops do not replay; stationary facing does. Replay requires the creature's current map and
Instance to match the spline. A curve the client cannot represent sends a stop instead of malformed
path bytes. Run-speed changes send the forced-speed packet to the owner and the spline-speed form
to observers. Stand-state changes acknowledge the owner, including forced standing after damage.
GameObject CREATE is followed by all four rotation fields. Later changes send VALUES through the
object's AOI Grants without replacing the client object or its Grant. Encounter equipment changes
send virtual item displays through creature AOI, and late entry restores them after CREATE.
DynamicObjects use a separate AOI layer and a map, Instance and cell index. The end of a Ground Area
removes their Grants and sends DESTROY. Existing rows need the
[DynamicObject cell backfill](./danger-zones.md#dynamicobject-aoi-migration).

**Transports.** The [Transport module](../module/src/transport/mod.rs) runs each imported route
from the Realm Clock. Every Character in the open world of a Transport's current map holds its AOI
Grant, and those Grants come before other CREATEs so a Passenger's CREATE can name its Transport.
The CREATE carries the Path Progress as the phase within the current cycle, not as an uptime, and
the client moves the Transport from it. The world database's period can differ from the client's
by milliseconds per cycle. A small Path Progress keeps that error from multiplying over thousands
of cycles, so the client drifts only from its latest CREATE. Movement that names a Transport on the
mover's map boards a Passenger when the mover stands within 30 yards of its claimed place on the
Transport; later movement updates the offset, and movement without a Transport ends the Passenger.
As in CMaNGOS, the Module refuses an offset beyond 50 yards across or 100 yards up. Passengers, and
Characters leaving a Transport, are exempt from movement-violation scoring. While Passengers
remain, a 500 ms schedule moves their world positions with the Transport for AOI and zone changes;
it sends no movement. Late observers receive the Passenger's CREATE with the Transport GUID and
offset. Teleports and leaving the world end the attachment.

A route that crosses maps has a one-shot schedule for its next map change. World entry arms it. When
it fires, Characters on the old map lose the Transport's Grant and Characters on the new map gain
it. Each Passenger on the old map teleports with it, as CMaNGOS `Transport::TeleportTransport`
does: `SMSG_TRANSFER_PENDING` names the Transport and the old map, and `SMSG_NEW_WORLD` carries the
offset instead of a world position. The attachment survives the loading screen. On arrival the
Transport's CREATE precedes the Character's own CREATE, which names the Transport and the offset.

**Instance Removal.** Inserts and cancellations send the countdown only to the affected Character.
World entry replays the remaining time, or clears a stale countdown. Scheduled removal clears the
countdown before it recalls the Character home.

**Addon bridge.** The bridge parses STC envelopes before ordinary chat. Its connection limit allows
a burst of twenty commands, then two per second, and survives Character logout. Replies use the
recipient Identity's live Character and its connection. Malformed STC envelopes cannot enter party
chat. Commands received at Character selection or during a teleport do not run.

**Companions.** Companion commands use the local Group roster, leader, Sessionless Action Consent
and current map and Instance. The Module checks the optional authority member and exact combat
target before it calls the Package command handler. Application, the result and the private reply
commit in one transaction. A Package result of `WaitingForCapacity` rolls back the request.
Companion invitations and departures run as local Group actions, with consent checked in the same
transaction; a sessionless invitee accepts only when its own consent permits it. Sessionless
AreaTrigger crossings admit the party Instance, move the live entity and persist the Character in
one transaction. They keep vitals and generate AOI departures and arrivals for observers. A
Character Relocation row records the latest completed crossing for a repeat call, and Controller
selection clears it.

### Aura Relay

Every `game_aura` write goes through `Aura::insert_from_item`, `Aura::update` or `Aura::delete_row`
in `spell/tables.rs`, and each hands the change to the Aura Relay in `native/aura.rs`. For a
changed unit the Relay sends one Aura VALUES with all its Aura fields to the unit's viewers, and any
root or speed change. To the unit's own client it also sends the damage, power-cost and resistance
fields, spell modifiers and one Aura duration for each changed slot, unless the Character is in a
world port: the self CREATE after the port replays them. A channel's start and end go at once.

An Aura Relay Scope, `native::aura::relay_scope`, runs a closure. Inside it the Relay records each
unit that changes. When the outermost scope returns, it sends each unit's packets once, from the
unit's final Auras, in the order the units first changed. A write outside every scope relays at
once. These run as scopes: a cast's whole effect loop across every target (`run_spell_effects`,
`land_spell_impact`), one spell's passive Auras (`apply_spell_auras`, `apply_item_auras`), a
proc pass, `shed_auras`, a spell modifier's charge spend, the Aura tick, the Ground Area pass, a
channel's pushback, a talent rank, world entry's talents, passives and Form, an equipped Item's
Auras, a Form's passives, a Hunter pet's restored Auras, resurrection sickness, and a Character's
deletion and Transfer import. Aura projections stay per write, except that `shed_auras` refreshes
each unit once: a later effect of a cast can read what an earlier one projected, such as a heal
reading the maximum health a Stamina Aura raised.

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
loses it no longer receives it. `aura_relay_architecture_test` checks that only those three
functions write `game_aura` and that each calls the Relay. It cannot see a write behind a macro, or
a listed writer that calls the Relay on one branch and writes on another.

## Durable state and extension points

The Module owns Characters, Accounts, inventory, groups, guilds, Mail and auction state in one
Shard, or in the World Shard of a Realm that has a Realm Shard. Spatial reads use the indexed partition helpers, and AOI uses map, Instance and cell indexes.
Whole-world scans are limited by the Architecture Tests in `module/src/tripwires.rs`.
[`schema.md`](./schema.md) maps the tables.

Native connection, cipher and delivery tables are private. The Host connects in process as the
Shard publisher, and WoW clients receive only the packets the Module selects. HTTP access still
requires the Operator Gates; public tables are not a substitute for them.

Shards of one Realm call each other through SpacetimeDB outbox tables, as calls between databases.
Every Shard runs the same Module, so the outbox bindings in `module/src/remote_bindings/peer` come
from the Module's own `idc_` reducers; `scripts/idc-bindings.py` regenerates them, and CI checks
that they are current. An `idc_` reducer takes plain arguments and refuses a caller that is not a
Peer Shard. A call arrives as a short connection from the calling Shard, so `client_disconnected`
skips Peer Shards. Delivery is exactly once, and each call waits for disk writes on both sides, so
calls carry rare events and batches, never per-packet traffic.

A Realm can split into a Realm Shard and World Shards on the same Native Host. The Native Host's
logon and world listeners point at the Realm Shard, which keeps logon, Accounts, Sessions and the
Login Queue. `ShardRole::Realm { world }` names its default World Shard. Without explicit map
assignments, the existing one-World setup keeps routing creation, login and deletion to it.
Without any role, a Shard still holds the whole Realm, including Argus.

For two continents, the Operator lists each World Shard and the Realm Shard as Peer Shards of each
other with `operator_add_peer_shard`, then sets their roles with `operator_set_shard_role`.
`operator_set_map_owner(map_id, world)` assigns map 0 to the Eastern Kingdoms World Shard and map 1
to the Kalimdor World Shard on the Realm Shard. The Operator repeats both assignments on each
World Shard and lists the World Shards as Peer Shards of each other. A map has one owner, and reassignment is refused.
Once a World Shard has explicit assignments, creation and world entry refuse maps it does not own.
Existing Characters must already be on their owning World Shard before enabling assignments.

The Realm Shard has no world import. The Operator calls
`operator_set_character_start_map(race, class, map_id)` there for each supported race/class pair,
using the World Shards' imported `game_start_position` rows. This small table contains only routing
facts and supports class-specific starts. Missing routes return a Character-create Refusal. The
World Shard still applies the gameplay rules and checks its actual start map before creation.

The Character directory (`game_character_directory`) maps a Character guid to its Account and World
Shard. Creation and deletion send IDC changes. Setting a World Shard role reports existing Characters
and can be repeated to refresh the directory. Assigning a map on a World Shard also reports its
Characters after the Realm Shard has its map assignments. Directory versions retain delete tombstones
so late answers cannot restore deleted entries. Successful selection replies also apply their directory
changes before the client receives the packet. The version and owner live apart from Character-owned
state. A Transfer changes the owner only through an update from the current World Shard with a
newer revision. World Shards carry a directory clock across each Transfer, so late updates cannot
undo a round trip.

A Character-list request asks each World Shard named by the Account's directory entries. With
explicit map assignments and no Characters, it sends an empty list directly. An existing one-World
setup asks its default World Shard even before its directory has been filled. Replies carry a request
id; the Realm Shard sums their count bytes and appends their entries into one `SMSG_CHAR_ENUM`. Selection requests are serialized
per connection. A refused or failed enumeration closes the World Session, and a ten-second deadline
also closes it if an answer never arrives. Closing a connection removes its pending selection.
Late replies can update the directory but cannot send a packet to the departed connection.
Creation and deletion Refusal packets return through the World Shard's error envelope.

The Realm reserves each case-insensitive Character name before it sends creation to a World
Shard. Pending reservations also count toward the Account limit. A successful creation reply or
Character profile binds the reservation to its guid. A confirmed World refusal releases it;
a timeout, connection close or Host restart does not. Confirmed deletion releases the name, and
Transfer keeps it reserved. World Shards accept creation only from their Realm Shard, so direct
Operator and synchronous Package creation on a World Shard cannot bypass reservation. Asynchronous
[Package creation](package-api.md#asynchronous-package-character-creation) requests a Realm reservation
and Package-owned Account before the World creates its sessionless Character. A single-Shard Realm
keeps synchronous creation and checks names without case distinctions.

Each World Shard reports a complete Character profile snapshot before new creation opens. This
includes an empty World Shard. The Realm records readiness only after accepting every batch of the report,
including its names. Conflicting existing names refuse the report and keep creation closed for
that World configuration. A report made during Character Transfer does not establish readiness.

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
after each later one, up to 30 s. A resend goes to the back of the lane. A call is abandoned when a
resend falls due after the Operator removed its target from the Peer Shards, or when the Operator
abandons it ([Abandoning a Peer Call](character-transfer.md#abandoning-a-peer-call)). Each kind
decides what happens:

| Call | Refused | Undelivered | Abandoned |
| --- | --- | --- | --- |
| Package creation Request | Settles `Refused` | Resends | Settles `Refused` |
| Package creation Grant | Releases the name and sends a refused Complete | Resends | As refused |
| Package creation Created | Resends | Resends | Settles `Created` |
| Package creation Complete | Resends | Resends | A refused one resends; a created one drops |
| Package guild Request | Drops | Drops: a resent command could overtake a later one | Not resent |
| Package guild Invitation | Resends | Resends | Drops; the next change sends it again |
| Package relocation Import | Aborts, restores the source body, settles `Refused` | Resends | As refused |
| Package relocation Moved and Release | Resend | Resend | Resend |
| Character profiles | Resends | Resends | Settles; its deletions stay in `game_unconfirmed_deletion` for the next full report |
| Mail Parcel | Routes again after 1 s to 30 s | As refused | As refused |
| Group request | Replays the Refusal, or "Party request unavailable" | As refused | As refused |
| Realm chat line | Replays the Refusal, or "Party request unavailable" ("Guild request unavailable" for guild and officer) | As refused | As refused |
| Meeting Stone request | Replays the Refusal, or "Meeting Stone request unavailable" | As refused | As refused |
| Instance reset, first leg | Replays the Refusal, or "Instance reset request unavailable" | As refused | As refused |
| Package Group command | Logs and drops | As refused | As refused |
| Realm communication request | Tells the player unavailable | As refused | As refused |
| Realm communication query | The World Shard drops out of the query | As refused | As refused |
| Realm communication answer | Settles; the query's 15 s deadline goes on without it | As refused | As refused |
| Instance entry | Ends the entry refused: the player sees "Unable to enter that dungeon", a Package relocation is refused | As refused | As refused |
| Instance admission | Answers the entry's source refused, with the reason | As refused | As refused |
| Instance entry answer, reset result | Settles; the entry's 60 s deadline or the reset's expiry covers it | As refused | As refused |
| Instance reset | Answers the actor's Shard that this target could not reset | As refused | As refused |
| Guild command and `.guild create` | Replays the Refusal, or "Guild request unavailable" | As refused | As refused |
| Guild Payment (charter or emblem) | Refunds; a refused charter purchase deletes its charter | As refused | As refused |
| Guild TurnIn | Keeps the charter | As refused | As refused |
| Guild Close or Reconcile | Resends while the Realm Shard is a Peer Shard | Resends | Settles; the Realm's Petition stays open |
| Guild Verify | A charter the Realm has no Petition for is deleted | Settles | Settles |
| Auction request | Refunds its transaction and replays the Refusal; a list request ends | As refused | As refused |
| Auction page | Settles; the World Session's list request ends after 30 s | As refused | As refused |
| Other auction answer | Resends | Resends | Resends; `operator_abandon_peer_call` refuses it |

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

An outbox table is one ordered lane to each target, with one message in flight. These kinds share
the lane, so each call waits for the round trips of the calls queued ahead of it. No World Session
waits on them: a Package polls their results, and a Mail waits in its recipient's mailbox anyway.
Package relocation calls and Mail Parcels toward a Shard refuse its removal
([Removing a Peer Shard](character-transfer.md#removing-a-peer-shard)).

### Peer Reports

The Realm Shard reports Groups, Group Characters, guilds, guild memberships, Character profiles and
Package guild invitations to its World Shards as Peer Reports ([ADR
0010](adr/0010-peer-call-channel.md) decision 7). `native::peer_call::report` owns the lane and
`native::realm_report` the content. A change marks its keys in `game_peer_report_key` for each World
Shard. A key marked again while it waits keeps its row and its place. When no report to that World
Shard is in flight, `send_peer_report` builds one from the oldest marked keys, with the state of
each as it stands then, one directory revision, and the Group events after the last one that World
Shard accepted. The report travels in `game_peer_report` to `idc_peer_report(kind, payload)`, whose
signature is frozen as `idc_peer_call`'s is, and runs through the same dispatcher and the same
Refused and Undelivered rules.

Accepted deletes the keys the report carried; a key marked again while the report was in flight went
to the back of the lane, so it goes after the keys that waited. Refused or Undelivered resets the
keys the report carried, and the next report waits 1 s after the first failure and twice as long
after each later one, up to 30 s. A World Shard that refuses for an hour therefore holds one due row
and one key per changed value, not one snapshot per change. Nothing is resent: each attempt is a new
report of the current state, so no report needs abandoning. When the host deletes a report's outbox
row without a result, because `peer_report_answered` failed, the ten-minute check counts the report
as Undelivered.

Events go first: a report carries keys only with every pending event, so a report of one key
carries that key and all pending events. A report carries at most `key_cap` keys and `event_cap`
events, 256 each at most. A failure halves the cap of what the failed report carried, its keys if
it carried any and otherwise its events; an accepted report doubles the event cap, and the key cap
too unless it was a probe (below). A panic, an exhausted budget, or a Refusal other than "caller is
not a Peer Shard" blames the report; an outage, a missing receiver or an older Module blames
nothing. A blamed failure shows the World Shard runs reports, so the next report goes after 1 s;
other failures wait 1 s doubling to 30 s. Only a report that carried one key blames that key, since
a key marked again during the flight is no longer counted among the report's keys. A key that
failed alone is sent only alone, when it is the oldest key that is not held, so the keys behind it
wait for it; marking it again while it waits keeps its place, and marking it again while it is in
flight sends it to the back.

When a report of one key and pending events fails with blame, the next report carries those events
alone. If that report is accepted, the key is to blame and counts one failure; if it fails, the
events are, and reports carry events alone until one is accepted, halving down to one event. A key
that fails three times is held: it waits 10 s before it is sent again, and every later hold lasts
twice the one before, up to 10 minutes. After its first hold a key is held again on its next
failure, so a key the World Shard can never apply costs one failed report per hold, at most one
every 10 minutes, however often it changes. An accepted report of the key deletes it, and with it
its holds. The Operator finds keys that have been held with `SELECT * FROM game_peer_report_key
WHERE held_until > 0`, and the reason in the log line that names the key's kind and subject. An
event that fails alone three times in a row is dropped, and an error names its kind, recipient and
Group; the count starts again when another event is the one sent alone. While only held keys wait,
the due row sleeps until the first release, and a new key, event or replay wakes it at once.

After fixing a World Shard that failed on many keys, run `operator_report_character_profiles` and
`operator_report_realm_guilds` on the Realm Shard to send them again at once: they mark profiles,
guilds and memberships with no failures or holds. Listing the World Shard again resends every key
the same way.

The report's BSATN is also halved, keys before events, until it fits in 1 MiB. In SpacetimeDB
2.14.0 an IDC message is an HTTP request to the receiving host, whose route keeps axum's 2 MiB body
limit; the host retries a larger message forever without calling the result reducer, so its lane
would never move again. A key that alone exceeds the size is held; an event that does is dropped.
Building a report reads no data that can panic, so a report always leaves its due row rewritten.

A World Shard of this Realm receives every Group Character, guild, membership, profile and Package
invitation key when it becomes one: when the Operator gives it a map or an Instance host, when the
Realm Shard takes its role, and when the Realm Shard lists it again while it is still one. A
Group goes with the Group Characters of its members. `game_peer_report_replay` marks these keys
512 rows at a time in scheduled batches, so no reducer call grows with the Realm; the keys it marks
start with no failures or holds. Before the projected guilds, the replay projects every guild the
Realm Shard held from before its Shard role, with a membership record for each member, so a new
World Shard receives those too. Removing a Peer Shard drops its keys, due row and replay; the result
of its in-flight report then has no effect.

A report that carries a guild membership also carries that membership's guild, so a key order that
puts a membership ahead of its guild, after a guild key was marked again in flight, never leaves a
World Shard with a member of a guild it has not projected.

The receivers keep their revision fences. Group revisions equal to the stored one apply, and older
or equal Character, guild, membership and profile revisions do not, so a report built before a
Transfer or a Realm restart cannot undo a newer value. A guild whose id or name belongs to a World
Shard's guild from before its Shard role is skipped and logged, as is a membership in or out of such
a guild; the rest of the report applies. A projected guild that still holds the name of another
projected guild loses that name when the holder's projection is older: the Realm Shard renamed or
disbanded the holder since, and its own entry follows. A snapshot from before Peer Reports that is
older than the holder's projection is refused instead.

Group events are edges, not values. The Realm Shard keeps each one in `game_peer_report_group_event`
for 15 s, or a Package invitation for the invitation's 120 s, because `game_group_event` keeps rows
for 1 s only. The due row records the newest event its World Shard accepted, and a report carries
only later events, so a refused and rebuilt report delivers each event once. A World Shard also
records the newest event it applied from each Realm Shard, in `game_peer_report_seen_event`, and
skips events at or before it, so a report sent again after its result was lost plays no event
twice. Each event carries the
revision of the change that raised it, and a World Shard that held the recipient's Group membership
at a newer revision before the report arrived drops the event, as it drops an expired one. Because
events go first, no report built after an event reaches the World Shard before it, so only a newer
membership from outside the lane, such as an Instance admission snapshot, drops an event.

When a cap splits the keys and events of one change across reports, a World Shard can apply a
roster after the events it raised. A flood of more events than the cap within their 15 s holds keys
back until those events are delivered or expire. A client may then see, for example, some of the
1,600 answers of a 40-member ready check before the roster that names their senders, or a roster
refresh between two of them.

World Shards report their Characters to the Realm Shard the same way, as `CharacterFacts` values:
a Character's Group presence, or its guild facts, with the Package authority its actions go under
for a Package Character. A World Shard keeps the latest unsent presence of each Character in
`game_character_fact_report` and the latest unsent guild facts in
`game_character_guild_fact_report`, by value, because a Transfer's source no longer holds the
Character when its departure goes out. Each has its own key, `CharacterFacts` or
`CharacterGuildFacts`, for the Realm Shard. A newer value replaces an unsent one, so the five-second
Member Stats refresh of a grouped Character costs one row and one key per part, not two IDC
messages. A Transfer's departure reports presence alone: it signs nobody off the guild, and guild
facts still waiting go out with their own Character snapshot. A Package Character's five-second
refresh reports presence alone, as it did before. `native::fact_report` builds these reports as
kind 5 and applies them on the Realm Shard through the same lane machinery: oldest keys first,
caps, holds, the 1 MiB size cap and the wake on a new mark. A World Shard carries no Group events.
The builder follows the report's peer: a World Shard builds facts for its Realm Shard, and a Realm
Shard builds its state for every other peer.

The Realm Shard checks that the calling World Shard holds the Character (its directory entry,
Account and World Shard; online facts also need the current World Session; a Package Character's
facts need its Package authority) and then stores the Group row or the guild row; the three Realm
tables of Character facts stay apart. Facts that fail this check, such as a departure that arrives
after the Character moved to another World Shard, change nothing and hold back no other Character:
the report is still accepted. The revision fences of the Group and guild rows then order a
departure and an arrival from two World Shards as they did when each was its own message. Any other
error refuses the report, so the lane isolates that part's key and holds it, as it holds a Realm
Shard's key; the Character's other part goes on. Guild facts that change no online state or World
Session store the guild row without republishing the guild.

A World Shard that cannot reach its Realm Shard keeps one row and one key per part of each Character
whose facts changed since: its online Characters, whose waiting keys the Member Stats refresh marks
again without adding a row, and the Characters that left it. Removing the Realm Shard from a World
Shard's Peer Shards drops these rows. Listing it again reports nothing by itself: a grouped
Character reports within five seconds, and an ungrouped online Character only at its next presence
or guild change, so its Realm rows stay as they were until then.

### Upgrade Character name reservations

Close gameplay and drain Character selection and Transfers. Publish all Shards, call
`debug_repair_after_publish`, then call `operator_report_character_profiles` on every World Shard.
Before reopening creation, check that `game_character_names_ready` covers the default World,
all map owners and all Instance hosts, and that every live directory guid has its reservation.
Existing names that differ only by case must be reconciled before their report can succeed; this
upgrade does not rename Characters. Reports use batches of at most 128 profiles; durable progress
counts each batch once, and a refused batch cannot establish readiness. World reports retry a
refused delivery, so inspect the refusal instead of repeatedly publishing.

The new reservation, readiness and report-progress tables start empty, so creation stays closed until these reports finish. Existing names
and pending reservations remain durable on subsequent updates. Never remove a pending reservation
just because its connection or selection deadline expired: its World creation can still commit.
The profile receiver accepts the previous payload shape, but all Shards must run the new revision
before new creation opens. Old creation replies and profile outboxes must drain before this update.

### World Sessions and communication

Login and deletion route by Character guid and Account. Login sends the owning World Shard Account
and Session copies, then hands the World Session over by Handoff. Logout hands it back. The Realm
Shard records which World Shard holds the away World Session, so changed Accounts and Sessions, and
a request to end that World Session, go to that Shard. The Handoff row retains the Character guid
for arrival. The Login Queue counts away World Sessions toward its session limit. From `CMSG_PLAYER_LOGIN` until the Handoff, the Realm Shard
refuses further selection requests of that connection. If the World Shard does not answer within
ten seconds, the Realm Shard closes the World Session.

A cross-map teleport to a Peer World Shard starts a Character Transfer when the client acknowledges
its world port. The source leaves the world and sends one manifest batch over IDC while both copies
stay fenced by Escrow. A successful import permits the source finish cascade. The Realm Shard then
moves the Character directory entry and the away World Session together. The target releases its
arrival fence before the source writes the Handoff marker. Adoption enters with WorldPort and the
saved teleport counter, on the same connection. A refused import restores the source position and
closes the World Session. See [Character Transfer](character-transfer.md) for crash recovery.

Whispers and `/who` route through the Realm Shard as [Peer Calls](#peer-calls) of the
Communication kind. A `/who` asks each configured World Shard for the current matches. A whisper
asks only the World Shard where the Realm Shard's Character names and away World Sessions place its
target; a target they know to be offline gets "no player named" at once, and a name that a World
Shard has not reported yet asks every World Shard. The Realm Shard checks the replies against the
Character directory and away World Session. `/who` keeps the existing faction, name, level, guild,
class, race and zone filters and 49-entry limit. Each World Shard lists at most 49 matches and
counts the rest; the Realm Shard sums the counts, takes each Shard's matches in turn, each Shard's
by name, and lists 49 with the total. A World Shard that cannot run its part (Refused or
Undelivered) drops out at once, and one that has not answered after 15 seconds drops out then. The
reply comes from the Shards that answered: a `/who` lists and counts what they found, and a
whisper whose target no answering Shard holds gets "no player named", never a delivery. A query
that no World Shard answered gets the unavailable notification, and so does a whisper routed to
its target's Shard when that Shard does not answer: the Realm Shard knows the target is online.
Ambiguous online names return unavailable. Character Name Reservations prevent new duplicate names
across World Shards. A whisper the Realm Shard would refuse (an empty line or the Addon language)
is refused on its World Shard before it leaves.

Replies carry the original Account, Character guid and connection id. Delivery uses the current
World Shard and repeats the recipient and ignore Gates there. A refused delivery retries every
250 ms for at most 15 seconds, so a resolved recipient can move through Transfer without receiving
duplicate packets. An in-flight IDC is never retried. A reply cannot reach a different Character
or a replacement connection, and delivery waits only while that Character remains away from the
Realm Shard. These are independent World Shard snapshots, not a simultaneous Realm snapshot: a
Character in the Transfer gap may be absent from a query, and away or zone facts can change after
the query.
No movement updates are sent to the Realm Shard for this feature.

A Realm chat line (party, raid, raid leader, raid warning, guild, officer) and a guild event that
every member gets alike go as [Fan-outs](../CONTEXT.md#chat), not replies. The Realm Shard computes
the audience from the Group or guild roster it owns, splits it by the World Shard its directory
names for each recipient, and sends one `game_world_fan_out` row per World Shard that holds any,
carrying the packets once and the recipients they are for (at most 1,000 recipients a row, about
32 KB). That World Shard sends them, in one reducer, to each recipient whose World Session is in
the world there and, for guild and officer lines, who does not ignore the speaker (party and raid
lines ignore no one, as in vmangos). A recipient on a same-Shard loading screen keeps its World
Session there and gets the line.

A recipient crossing World Shards gets a party, raid, guild or officer line once, after it arrives,
as vmangos delivers to every Group member's session (`Group::BroadcastPacket`, `Group.cpp:1485` at
d9173eca) and every guild member it finds (`BroadcastToGuild`, `Guild.cpp:613`):

- The World Shard a Fan-out reaches hands the line back to the Realm Shard (Peer Call kind 9,
  `HandBack`, which names the Fan-out and the recipient) when that recipient's Transfer is pending
  there, or when a Transfer released the recipient's connection from there in the last 15 seconds
  (`game_world_released_connection`). It skips a recipient whose connection simply ended.
- The Realm Shard sends on only a line it sent to that World Shard for that recipient, from its own
  copy. It keeps a Fan-out a recipient in transit may need, after its World Shard ran it, until the
  line expires 15 seconds after it was spoken, at most 8 MB of them per World Shard
  (`game_realm_fan_out_lane.kept`); one reaper deletes expired rows once a second while any exist.
- It keeps the handed-back line (`game_realm_handed_back`) until the recipient arrives somewhere
  after the line was sent: its away record's arrival stamp is newer than the directory revision the
  Realm Shard read when it sent the line. So it never sends the line back to a World Shard the
  recipient has not arrived at since, and it sends it to the source again if the Character went
  there and came back. It sends the line on at the directory move, or within a second of any other
  arrival, as a Fan-out to that one recipient with the line's own sequence number. It drops the
  line when the World Session ends.
- A World Shard whose Handoff for the recipient waits for adoption keeps the line as a [Parked
  Line](../CONTEXT.md#chat) (`game_world_parked_line`, at most 32 lines and 32 KB a Character; past
  that the lowest sequence numbers go, and a late line older than all of them is not parked). At
  adoption it sends every Parked Line in sequence order, with the ignore Gate, so lines that came
  straight and lines that came back arrive in the order they were spoken. When a reaped Instance
  sends the Character on instead of entering it, it hands them back.

Each line reaches a recipient at most once: the Realm Shard puts each recipient in one Fan-out, a
refused Fan-out committed nothing, a hand-back is one call that is never resent, and a kept or
parked line is deleted in the transaction that sends it on.

One World Shard's Fan-outs arrive in the order the Realm Shard sent them, so a recipient that
stays on its World Shard hears one speaker's lines in order, and a crossing recipient hears its
Parked Lines in the order spoken. A handed-back line that reaches the target after adoption is
sent at once, after the newer lines sent straight there:

- The source sends a hand-back and the Transfer's directory move on its one Peer Call lane (the
  move is kind 13), so a hand-back queued before the move reaches the Realm Shard first, and the
  Realm Shard sends the line on at the move, ahead of the release and attach that end in adoption.
  It is late only when the Realm Shard's lane to the target holds a longer backlog than that
  release and attach.
- A Fan-out that reaches the source after a Transfer released the connection is late by the
  backlog on the Realm Shard's lane to the source, at most the line's 15 seconds.
- Before the directory move became kind 13 (#1520) it used an outbox of its own, ordered against
  nothing on the source's Peer Call lane: a hand-back waited behind that lane's whole backlog, at
  most the line's 15 seconds. In a boat crossing, about 400 hand-backs and 0.65 seconds of
  backlog, a member could hear lines spoken after the move before older handed-back ones.

Lost still:

- a line whose Fan-out expires, 15 seconds after it was spoken, before the recipient's World Shard
  can send it, which includes a crossing that takes longer;
- a line for a recipient in transit when the Realm Shard already keeps 8 MB of answered Fan-outs
  for that World Shard;
- a Parked Line older than a Handoff's 30-second wait, when a stuck Transfer is adopted later;
- the Parked Lines with the lowest sequence numbers past 32 lines or 32 KB a Character;
- a line for a World Session that ends; a Transfer that turns back ends its World Session;
- a hand-back the Realm Shard refuses or cannot run (an older Module, an outage);
- the lines spoken during a login (Feature Ledger, `chat_messages`): from the Realm Shard accepting
  the world entry until the World Shard's report of the Character reaches it after adoption, the
  Realm Shard addresses the connection it was last told of. A login on a new connection parks
  nothing; a re-entry from character selection on the same connection parks party and raid lines
  but not guild and officer lines, which wait for the Character's presence.

Guild events are not kept: vmangos sends them only to a Character in the world (`FindPlayer`,
`ObjectAccessor.cpp:84`).

A Fan-out is sent again only after its World Shard refused it whole, every 250 ms for at most 15
seconds. The Fan-out lane is ordered against no other lane, so a guild event and the roster refresh
the Realm Shard sends after it on `game_world_delivery` can arrive in either order. Replies to one Character (whisper
replies, auction notices, guild replies, invitations and rosters) stay one delivery each on
`game_world_delivery`. At most 1,000 Fan-outs wait for one World Shard's results; past that, the
Realm Shard drops new lines to it (`game_realm_fan_out_lane`), as a World Shard that is down holds
its lane's head row and every later one.

Mailboxes stay with their Character on its World Shard; letters cross Shards through the Realm as
described below. The Realm owns Auction Listings and serializes bid decisions across World Shards.
Guild membership and communication use the Realm authority described below. Friends and ignores use the Character profiles and presence described below. A Transfer carries the existing Character-owned manifest, not
Shard-owned social or economic state. Casts in progress are cancelled; melee, threat, AOI Grants,
Transport attachment and other omitted transient state do not survive. World departure also applies
the existing logout cleanup, including buyback cleanup and pet despawn. A Shard without a role or
map assignments retains its local teleport behavior. Sessionless relocation to an unowned map is
still refused.

Packages compile into the same Module and have its privileges. `module/build.rs` discovers their
source and registry markers. The supported operations and compatibility rules are in
[the Package API](./package-api.md).

### Contacts across World Shards

Contact lists remain Character-owned and travel in the Transfer manifest. Each World Shard reports
Character names, race, class and gender through the Realm directory, including Characters that have
never logged in. The Realm checks each report against the current World owner, then distributes
private, versioned Character profiles to its World Shards. Profile revisions are ordered separately
from directory revisions: a newer Character-selection reply must not discard an unseen profile.
A delayed report cannot reverse a directory deletion or replace facts from the current World owner.
Deleted profiles remain as tombstones. Refused profile deliveries retry while the destination is still
a Peer Shard. The old directory reducer remains available for outboxes committed before the upgrade.

Friend and ignore additions resolve these profiles and apply the existing self, faction, duplicate
and list-cap Gates in the owning World Shard transaction. Ambiguous names are refused. Name queries
also use the profiles, so the client can display remote contacts. Friend lists and login/logout
notifications use the existing Group presence projections, even for Characters without a Group.
Zone, level and away-status changes refresh that presence. Repeated or older presence revisions do
not send duplicate login notifications. Presence and profiles are asynchronous: a recent change may
remain unseen until its projection arrives; a Transfer may briefly show a friend offline.

A deletion removes references from contact lists on each World Shard. World entry and list requests
also discard contacts whose deleted profile arrived before a Transfer imported the list. Local
contact rows, including ignores used by whisper delivery, retain their existing ownership and Gates.

For an existing Realm, publish the Module to all Shards with gameplay closed, then call
`operator_report_character_profiles` on every World Shard. Wait for the Realm profiles to match the
Character directory and for `game_peer_call` and `game_peer_call_retry` to drain. Call the same
reducer on the Realm Shard to replay all retained profiles, including deletion tombstones, and wait
until its `game_peer_report_key` is empty before reopening gameplay. Login repopulates online
presence. Repeat the profile replay when adding a World Shard. No contact rows move during this
upgrade.

### Guilds across World Shards

`native::realm_guild` routes native guild requests and GM creation to the Realm Shard. It checks
Character ownership and the current World Session before applying membership, rank, invitation,
MOTD, information and note rules. Guild and officer chat, and guild events every member gets
alike, go as one Fan-out per World Shard, as group chat does. Roster replies filter officer notes using authoritative rank rights.

World Shards report guild presence and ignore lists as private, versioned facts, in the Character
facts of their [Peer Reports](#peer-reports). The Realm refuses
reports from former Character owners and old connections cannot take a replacement connection
offline. Invite admission uses the latest accepted target facts, then delivery repeats the ignore
Gate on the recipient's World Shard. These are asynchronous facts, not a simultaneous Realm
snapshot. Login, logout, level, zone and ignore changes refresh them.

A Transfer's source reports the Character to the Group stream but not to the guild: the stored guild
row stays online, so the departure sends no sign-off and no logout time, and the destination's
online report finds the row unchanged and sends no sign-on and no MOTD. The roster and the invite by
name count a member online while its World Session lives on any World Shard, the rule
[Groups across World Shards](#groups-across-world-shards) gives. Guild event delivery and the
petition offer use the same rule. A member that disconnects after the move is usually signed off
by the offline report of its destination. When a crossing ends without arrival, or that report
does not come, the Realm signs the member off when it drops the away record: it reports the member
offline at that moment, and a later offline report of the same connection changes nothing.

Guild snapshots and individual memberships have separate revision records. A guild snapshot never
implicitly removes its former members: each membership change carries its own revision and a
retained deletion record. This prevents a delayed roster from clearing a newer guild membership.
World projections update the existing guild tables and AOI fields. Character Transfer preserves
these projections; actual deletion reaches the Realm through the Character directory and applies
leader succession or disband there. Guilds and memberships reach World Shards as [Peer Reports](#peer-reports).
`operator_report_realm_guilds` replays current guilds and disband records.

No reducer moves guilds, guild petitions or Listings from a World Shard to the Realm, so a
populated single-Shard Realm cannot be split in place
([ADR 0010 decision 11](adr/0010-peer-call-channel.md#11-deletions-that-need-no-design)).
`operator_set_shard_role` refuses a World role to a Shard that holds any of them. A World Shard
that took its role before this refusal and holds local guilds refuses native guild and charter
requests, and skips a projected guild with the id of one of its local guilds.

Guild charters, signatures, renames, offers, declines, founding and emblem purchases also use the
Realm. The World checks NPC access and the purse, debits copper and creates a purchased charter
before queuing its durable request. `game_guild_transaction` records that request until its result
settles. Requests travel as [Peer Calls](#peer-calls) of the Guild kind, and only to a Realm that is
a Peer Shard. Each transaction step carries an id that its `game_guild_transaction` row stores, and
its result settles only the open row with that id, so a resent Close or Reconcile settles once.
Realm refusal returns a payment's copper and removes a provisional charter; acceptance keeps the
charge. A call the Realm could not run committed nothing there, so it settles the same way. A
refused turn-in keeps its charter; founding consumes it only after Realm acceptance. A charter
cannot be sold while its purchase or turn-in waits, so the settlement finds it in the bags. A
Close of a charter whose Petition another Character owns closes nothing. A repeated result cannot charge, refund or
consume again.

Refunds update the live purse or the stored Character after logout. If the purse has filled while
the request was pending, settlement credits only the space available and retries the remaining
copper. Cross-map teleport and Transfer refuse while a payment or turn-in is pending. Character
deletion refuses while any guild transaction is pending, reconciliation and closure included.
Ordinary movement, logout and other inventory actions can continue. Destroying a charter, or
discarding a sold charter from buyback at logout or login, closes its petition. Charter destruction
during a request is reconciled after its result. Every world entry of a Character that holds a
charter, at login and after each WorldPort, compares held charter item GUIDs with the Realm's
petition, closes a petition whose charter is missing, and removes inert items only after an explicit
Realm absence result. A Character with no charter sends nothing at world entry. A charter removed
without a closure, for example by an operator while its owner is offline, leaves its petition open
until the reconciliation after the owner's next guild transaction; a charter purchase that the
Realm refuses for that petition is one, so the next purchase succeeds. Pending reconciliation and
closure retry refusals. They do not hold movement within the Shard, but they refuse Transfer,
cross-Shard teleport, Instance admission on another Shard, Package relocation and Character
deletion: the transaction row and its retries stay on this Shard, and a retry sent after the
Character returns would carry a stale charter list. A refused AreaTrigger teleport tells the client
to try again. A Character on a taxi flight ignores AreaTriggers, as the reference does.

Publish the Realm Module before the World Modules and drain guild outboxes before changing their
private operation encoding. Sessionless guild mutations remain refused in the split topology;
single-Shard purchases and petitions retain their local atomic transaction.

### Mail across World Shards

The sending World checks the mailbox, resolves the recipient from Realm Character profiles, and
commits postage, attached copper and removal of the attached item with the Mail. A local recipient
receives it in that transaction. Otherwise `native::realm_mail` sends the complete letter to the
Realm as a [Peer Call](#peer-calls) of the Mail kind. It preserves the creation time, Delivery Delay, sender
kind, COD price, item state and any attached Letter Copy's text. This path also carries returns,
COD payments, Reward Letters and Auction Mail.

The Realm routes each letter through the Character directory. The receiving World requires a
resident Character with no Transfer fence, then commits the Mail, Item Text and Mail Timer together.
IDC executes each call once. A destination that refuses or cannot run the call commits nothing, and
the sender retains the letter in a scheduled retry; the Realm consults the directory again before
every attempt. Transport delay does not refund
or duplicate value. An absent directory entry waits for a profile; a deletion tombstone returns a
Character's letter once, or discards a letter that cannot be returned.

Inbox reads, item pickup, COD debit, Letter Copy creation and money pickup remain local transactions.
An accepted COD pickup queues its payment in that same transaction. Mail transfers with its recipient;
Mail Timers wait behind the Transfer fence and resume after release or rollback. Transfer carries the
Item Text referenced by inventory, Mail and legacy value rows, allocating new local text ids and
rewriting references on arrival. Text ids share the Mail id space, so importing text consumes an id
before future Mail can use it. Older destinations refuse the additional text payload.

Do not transfer Characters carrying Letter Copies to an older Module. A missing text record refuses
the delivery or Transfer rather than dropping the text.

### Groups across World Shards

`native::realm_party` routes native party and raid requests, Realm chat lines (party, raid, raid
leader, raid warning, guild, officer), Meeting Stone requests, the first leg of an Instance reset
and Package Group commands to the Realm Shard as [Peer Calls](#peer-calls) of the Party kind, and
only to a Realm Shard that is a Peer Shard: one that a World Shard no longer lists would change a
Group whose Peer Reports and chat lines that World Shard then refuses. Otherwise the World Session
hears at once that the request is unavailable. Nothing of this kind is resent: a resent command could overtake a later one, such as
an invite after a kick. Calls from one World Shard keep their order, so two commands, or a command
and a chat line, of one Character arrive in the order sent, and a refused one does not reorder the
next. A World Shard runs a chat line's flood limit and `realm_chat::line_text` before the line
leaves, and the Realm Shard runs `line_text` again. As in vmangos, an empty line is dropped after
the flood limit counted it, and a line in a language the speaker does not know is refused before it
counts. The Realm checks
the requesting Account, Character, connection and source against its directory and away record.
It applies the existing Group rules and sends versioned Group projections to its World Shards.
Per-Character membership revisions survive Transfer, including tombstones after departure, so a
late Group snapshot cannot undo a newer membership. Disband snapshots settle rolls on the World
Shard that holds the loot; each roll records its Group, so a late disband cannot settle a new
Group's rolls. A projection restores membership after
Character import; membership itself does not move in the Transfer manifest.

Presence carries Character names, faction, class and Member Stats. World entry and departure
publish presence; the existing five-second Member Stats schedule refreshes grouped members and
their roster projections. Presence reaches the Realm Shard as Character facts in a World Shard's
[Peer Reports](#peer-reports). A World Shard change counts as new presence. Group projections reach World
Shards as [Peer Reports](#peer-reports). Applying a snapshot compares
the visible roster before and after the change, so a newer presence snapshot also repairs missed
client roster notifications. Transient Group events expire after fifteen seconds.
The Realm checks current connection ownership before accepting those facts. World Shards retain
remote Member Stats for their local party frames. Group chat selects the authoritative Realm
audience and goes as one Fan-out per World Shard, which repeats the connection Gates for each
recipient. Group events
are delivered only to their original connection; login restores the roster and pending invite.

A Transfer's source reports the Character offline when it departs, and the destination reports it
online only once its client is in the world there. The Character directory moves in between, so
the source's report goes stale. The Realm Shard counts a Character online while its World Session
lives on a World Shard other than the one that reported it offline. Group invites, invites by name,
promotion to leader, the inviter check when an invite is accepted, Meeting Stone Seekers and
Instance resets use this rule. The move republishes the Character, and the Realm sends World
Shards a stale report with the rule applied:

- While the moved World Session lives, the copy is online at the revision of the Character's
  directory version. The directory owner set or observed that revision, so the presence reports it
  computes later are newer. The copy has no Member Stats, so party frames show the member as
  loading and friends see no change until the destination reports.
- While a newer World Session of the Character exists, the Realm sends the stale report unchanged,
  and World Shards keep their copy until that session reports.
- While no World Session of the Character exists, the copy is offline at that revision plus one. A
  new World Session reports its profile, which advances the directory version, before it reports
  presence, so its presence is newer than that copy.

A presence report that the owner computed before a later directory change of its own can arrive
after a copy at that change's revision; World Shards then keep the copy until the owner's next
report. Until the move reaches the Realm, the source's report stands and the Character counts
offline. A Character that disconnects after the move counts online on the Realm until its World
Session close arrives; World Shards keep the online copy until the Realm next publishes the
Character. Package Characters have no World Session and keep their reports.

Shard-local Group mutations are refused when a World Shard has a Realm Shard. Sessionless Group
actions are not supported in this topology; single-Shard behavior is unchanged. An existing multi-Shard Realm requires migration of its Group state before
this revision is deployed. This change does not supply an automatic Group migration.

Dungeon admission uses this Realm-owned membership and durable Instance Placements across the
configured Instance Shards. See
[Instance lifecycle](instance-lifecycle.md#dedicated-instance-shard) for admission, return and reaping.


### Meeting Stones across World Shards

The World admits a Meeting Stone use against its resident Character and GameObject. It sends the
admitted dungeon area through the same ordered command stream as Group requests. The internal JOIN
body contains that area as a four-byte integer; the client still sends a GameObject guid. The Realm
checks the source World and current World Session, reads authoritative Group membership and class
facts, and runs the existing Queue and Stone Add rules. Team and dungeon area separate the queues.
LEAVE and INFO use the same stream, so they cannot overtake that connection’s admitted JOIN.

The Realm owns `game_meeting_stone_seeker` and `game_meeting_stone_party`. Stone Adds use the Realm
Group join core. Group publication includes every roster affected by the resulting events, including
Parties formed or filled by another Character’s request. Queue status, completion, added-member
notices and five-minute reminders use Group delivery, including its retry, connection and expiry
Gates. INFO reads current Realm queue state. No World maintains a second Queue authority.

A solo Seeker remains queued through Transfer in the same World Session. A Seeker whose current
World presence is unavailable is skipped; fresh presence resumes matching after arrival.
Returning to Character selection, disconnecting or replacing the World Session removes a solo
Seeker. Queued Party membership follows the existing Group rules, including offline members,
leader-only withdrawal, kicks and disband. Late presence cannot recreate a removed Seeker.

Stored layouts, IDC signatures and client packet layouts are unchanged. Publish the Realm and every
World before reopening gameplay. Queues from a single-Shard topology are transient: drain them
before splitting that topology; World-local queue rows are not imported. The Group migration
requirements above still apply.

### Auctions across World Shards

`native::realm_auction` sends admitted requests to the Realm as [Peer Calls](#peer-calls) of the
Auction kind, and the Realm answers with one. Worlds check the resident Character,
auctioneer, distance and item or copper before committing a durable request. The Realm owns
Listings, standing bids, receipts and expiry. Alliance, Horde and neutral remain separate Auction
Markets. Browse, owner and bidder pages read that authority; usable-item filtering uses the World’s
admitted level, class and learned proficiencies. The Realm needs the same item catalogue as the
Worlds. No Listing projection can become a second bid authority.

A World removes the listed item and debits the deposit in the transaction that queues the request.
A bid reserves the full offer. Realm acceptance keeps only the accepted price and refunds any
buyout excess. A refused Listing returns its item through Auction Mail and refunds its deposit.
A refused bid refunds its whole offer. A request that is Refused or Undelivered committed nothing
on the Realm, so the World refunds it and replays the Refusal; it is never resent. An outstanding
call is not permission to refund or repeat the operation. The Realm's answer is resent until it
lands, on Refused as well as Undelivered, because the Realm has committed what it reports; the
World accepts every answer it can decode and applies one only to its open transaction, so a
duplicate changes nothing. A page of a browse, owner or bidder list commits nothing on either
Shard and is not resent. A World Session has one list request in flight, as vmangos allows one
per session (`ReceivedAHListRequest`); another is dropped until the page or the request's failure
arrives, or for 30 s when the page fails on the Realm. The request carries the Character's learned
spells only when the usable-items filter is set. A request goes only to a Realm that is a Peer
Shard.
Accepted Listing receipts also remain on their source World to recognize repeated sell packets.
The Realm checks that the original Listing is still active before answering a repeat.

Cancellation first asks the Realm for the Auction Cut. The World debits that quote and sends the
Cancellation. The Realm checks the current cut again before committing. If a new bid changed the
cut, the Cancellation refuses and refunds the quoted amount; the seller can retry. An unaffordable
quote produces no answer, as on a single Shard. Logout before the quote is paid leaves the Listing
active; a payment already reserved can finish after logout.

`game_auction_transaction` retains each World payment until the outcome and refund settle.
Refunds credit a live purse or its stored Character. If it fills meanwhile, remaining copper waits
for space without saturation loss. Transfer, cross-map teleport and Character deletion refuse while
that transaction remains. Ordinary movement and logout continue. A result is applied once and only
the originating connection receives its command reply. While the Realm is down, the request waits
in its outbox, and the Character stays pinned until the Realm runs it and its answer lands; while
the World is down, the answer waits on the Realm. Every transaction ends either settled by its
answer or refunded by its request's failure, never both and never neither, unless the Realm's
database is lost while an auction call to or from it is unsettled ([a stranded auction
transaction](danger-zones.md#a-stranded-auction-transaction)). Auction Notices use the existing bounded Realm delivery path; Auction Mail remains durable
and follows its recipient through Transfer. The Realm refuses deletion of a seller or standing
bidder while it owns Auction value.

Before sending Character deletion to its World, the Realm records `game_auction_deletion` and
refuses later Auction requests for that Character. This closes the ordering gap between the
selection and Auction delivery streams. The guard remains after a client disconnect or selection
timeout. Only the matching World result or confirmed request rollback clears it; a successful
result updates the Character directory before clearing the guard.

A World Shard that took its role before `operator_set_shard_role` refused a Shard with Listings,
and still holds local Listings, refuses Auction requests, and their expiry waits.

### Honor across World Shards

Honor stays with its Character: `game_character_honor` lives on the Character's World Shard and
crosses in the Transfer manifest. No Peer Call carries honor, so no Shard of a split Realm sees a
whole team. Each such Shard closes the Honor Week of the Characters resident on it, but gives
standing 0 and neither awards nor decays rank points until a pass over the whole Realm exists.
[Honor](schema.md#honor-modulesrchonor) gives the pass and what keeps a Character from being closed
twice.
