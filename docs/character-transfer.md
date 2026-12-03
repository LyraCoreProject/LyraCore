# Character Transfer

A native teleport starts a Transfer when its destination belongs to a Peer World Shard.
A dungeon binding selects its hosting Shard, including a different Shard of the same map;
other destinations use map ownership. The source sends `SMSG_TRANSFER_PENDING` and `SMSG_NEW_WORLD`
first. It starts the Transfer at `MSG_MOVE_WORLDPORT_ACK`, while the client is behind its loading screen. A Shard without a role,
or a World Shard without map assignments, keeps the local world-port path.

`module/src/native/transfer.rs` drives the protocol through [Peer Calls](architecture.md#peer-calls)
of kind 13, `Transfer`, whose Traveller is the World Session (`native/transfer_call.rs`).
`module/src/transfer/mod.rs` holds the source and arrival fences (`game_transfer_out`,
`game_transfer_in`), planners, Store traits and retained Operator reducers. `transport.rs` holds the
row manifest and BSATN encoding. `tests.rs` and `harness.rs` exercise the protocol against Fakes.

## Ordering and recovery

Each numbered step commits in one transaction. IDC delivers each call exactly once and durably
returns its result to the source. A process crash rolls back an incomplete transaction; committed
outboxes and results resume on restart. A timeout alone never releases a cross-Shard source fence.

1. The teleport saves its origin in the World Session and persists its destination in the Character.
   The live entity has already left the world. Connection loss before acknowledgement restores the
   origin for a remote destination and marks the Character offline on its source.
2. Acknowledgement leaves the World Session's world presence, cancels a pending cast, freezes the
   offline Character behind its source fence and queues one kind 13 Import. It carries all manifest
   rows, Account and Session copies, connection proof, Character guid and teleport counter.
   Its Transfer id comes from the source's GUID allocator, whose ranges are distinct across Shards.
   Before this transaction commits, the source remains the sole copy. After it commits, only the
   queued call's result may settle the source fence. The source silently drops requests while this
   connection has a pending departure.
3. The target requires a Peer World Shard that names its Realm Shard, checks map ownership and
   Account ownership, imports through the existing idempotent import code, and writes an arrival
   fence and a WorldPort Handoff. All of these commit together. A refusal rolls back everything.
   A committed target is fenced and cannot enter the world yet; the source remains fenced too.
4. On IDC success, the source records the import attestation and runs the existing finish cascade.
   Deleting its Character and queuing the Realm Shard update commit together. On a refusal, or when
   the target could not run the Import at all (Undelivered: an older Module, a panic or an exhausted
   budget, all of which commit nothing there), it releases only an unconfirmed source fence,
   restores the origin and closes the World Session at once. A World Session Import never resends,
   because a player waits behind the loading screen. The
   host saves the target's answer before it runs this result reducer, and a host that stops in
   between resends the same message, which the target answers from its stored outcome without
   importing again. A result reducer that cannot run a step keeps the source fence ([a stuck
   Transfer](#a-stuck-transfer)).
   The target then has no copy. Source failure never assumes that a missing local receipt proves
   that the target failed.
5. The Realm Shard accepts an owner change only from the current directory owner, with a newer
   revision and the same Account. It updates the directory and the matching away World Session's
   `world` together. A move that the directory already shows succeeds without change. It refuses
   every other move, so the source keeps the target fenced and resends the same move with the
   channel's backoff (1 s doubling to 30 s).
   Each World Shard observes the arriving revision and advances its directory clock, so a round
   trip remains ordered even across different wall clocks. A closed or replaced World Session is
   not restored by a late update.
6. After the Realm Shard accepts, the source queues a target release. The target checks the exact
   Transfer, source and connection against its Handoff before clearing the arrival fence. The source
   writes the Handoff marker only after this release succeeds. The move and the release resend
   until they land and cannot be abandoned; they cannot roll back a committed import. A release
   repeated after it ran answers Ok. There is now one
   resident copy on the target even if the connection disappeared before adoption. If the source
   connection has closed, it asks the target to report World Session closure to the Realm Shard.
   The notice comes from the new owner and matches the old connection, so it cannot close a newer
   World Session.
7. The Native Host attaches the same connection to the target. `native_world_adopt` enters with
   `WorldEntry::WorldPort` and the saved teleport counter. A login returning from a reaped Instance
   instead retains `WorldEntry::Login` for its destination. Self CREATE finishes the loading screen.
   The source keeps its pending departure through the Handoff marker until connection cleanup.
   Adoption clears any pending departure left by an earlier visit to the target on this connection.
   If the connection is lost, the next login routes to the target through the updated directory.
   A crash after a marker commits relies on the Native Host's existing ordered Handoff delivery.

The fence reaper holds an unattested cross-Shard source. The normal success result confirms and
finishes it in one transaction, so the reaper cannot delete a native source without also retaining
its queued directory update. The target release works without adoption; an abandoned connection
cannot leave the Character permanently fenced. A release for a closed source connection also
removes the unused target Handoff.

## A Realm on two Module versions

Since ADR 0010 step 4.3 every Transfer step travels as Peer Call kind 13. A Shard on an earlier
release answers kind 13 as Undelivered, which commits nothing there:

- A World Session crossing toward such a World Shard turns back at once: the player is disconnected
  and the Character is back at its origin on the source, where the next login enters.
- A move toward such a Realm Shard, or a release toward such a World Shard, resends until that
  Shard runs the new release. The Character waits behind its arrival fence on the target meanwhile,
  and its player stays on the loading screen. After a disconnect the Character cannot be entered
  until the step lands: while the move waits the Realm Shard's directory still names the source,
  which no longer holds the Character, and while the release waits the target's arrival fence
  refuses world entry.
- A Package relocation's Import, move and release resend until their Shard runs the new release.

A Transfer queued on `game_native_transfer`, `game_native_transfer_moved` or
`game_native_transfer_release` before the publish settles through the old receivers and result
reducers, and its next step, or a resend, goes on kind 13. Publish the Realm Shard first, then the
World Shards, with gameplay closed, and open gameplay once every Shard runs the release.

## A Character too large to Transfer

A Transfer message carries the whole Character, so it can exceed the [Message
Ceiling](danger-zones.md#peer-message-ceiling). Mail is the store a player can grow: returned
letters reach a full mailbox. A Transfer measures the Character by exporting it as it would for the
Transfer, and keeps 64 KiB of the ceiling free for the Account, Session and proof it adds and for
rows the departure writes, such as a despawned pet's state. Kind 13's envelope around the blob,
those copies included, stays under 1 KiB
(`a_world_session_import_envelope_fits_well_inside_the_departure_margin`). A verdict that the
Character fits answers the rest of its transaction, so every Gate of one teleport shares one export
(`native::measure_transfer`); a verdict that it is too large answers for five seconds, so a client
that repeats a request cannot make the Shard export it for every packet. A player who deletes
letters can travel again five seconds later; the Operator's `operator_delete_oldest_mail` drops the
verdict at once.

- **When the teleport is asked for.** The teleport Gate (`world::travel_gate`) measures any teleport
  whose destination is on another Shard, and an Instance portal measures before it asks the Realm
  for an Instance. One too large is refused before anything changes: the Character keeps its place,
  combat, duel, trade, Group, battleground and channels. A system message tells the player to delete
  mail or items, and the log names the Character and the size, for example "Character 9 stays on this
  Shard, its Transfer refused: a game_peer_call message of 1000000 bytes exceeds the 983040 bytes
  allowed between Shards". An AreaTrigger then answers "Unable to travel there"; an accepted
  summon is refused with the message, keeps the World Session, and keeps its Summon Offer, so the
  player can accept again within its lifetime after deleting mail.
- **When it grew before the acknowledgement.** At acknowledgement the source departs and checks the
  real kind 13 Import before it queues anything. One over the ceiling is not sent: the source lifts
  its source fence, restores the
  World Session and sends the Character back to the origin saved at step 1, as vmangos does after a
  far teleport fails. The turn-back writes the origin into the Character row and sends a new
  `SMSG_NEW_WORLD`; that acknowledgement enters it on this Shard like any World Port. What the World
  Port already did stays done, as in vmangos: channels, single-target Auras, combat, duel, trade, a
  summoning ritual and a battleground are ended.
- **A Passenger.** A Transport crossing to another Shard goes through the same Gate. A Passenger too
  large to move leaves the Transport and is put back on the ground it walked aboard from
  (`game_transport_boarding`). A Passenger that boarded again from aboard, after a login, an arrival
  or a teleport, has no such ground and goes to a graveyard of its team on that map; with none
  there it is left behind as any refused crossing leaves a Passenger. A Passenger turned back at acknowledgement lands on the same point. Other
  refused crossings keep their old behaviour.
- **A reaped Instance or battleground.** A login, or a turned-back World Port, that must leave a
  reaped Instance for another Shard has no loading screen to turn back from. A Character too large
  then enters on this Shard instead: at its home bind if this Shard holds that map, otherwise at a
  graveyard of its team on an open-world map this Shard holds, and is told why once it is in the
  world. A Shard that holds only Instance and battleground maps has neither, so the login fails until
  the Character holds less; the error names it and its size, and the Operator can delete its oldest
  letters ([a Character too large to move](danger-zones.md#a-character-too-large-to-move)).
- **Leaving a battleground.** A Character too large to return where it queued is refused that
  teleport, then sent home; when its home is on another Shard too, it stays in the battleground,
  already out of its roster, until it leaves by other means or the battleground ends and the rule
  above places it at its next login.

A Package relocation of a Character too large to move settles `Refused` with the size as the reason
and restores the source body, as an abandoned Import does; see [Package relocation](#package-relocation).

## State carried and state dropped

The Transfer uses the existing Character-owned BSATN manifest. Items, skills, spells, quests, Auras
and other transported Character-owned rows travel in one batch. Ordinary Auras keep their absolute
expiry. Equip Auras from Items are excluded and rebuilt once at world entry. Spell and category
cooldowns travel with their absolute deadlines. See
[equip spell migration](danger-zones.md#equip-spell-migration) before updating existing Shards.
AOI Grants, the NativePlayer row, Transport attachment and other explicitly omitted transient rows
are rebuilt or dropped. A pending cast is cancelled before export. Melee, threat and other combat
state do not survive. The fractional health tick remainder and regeneration deadline travel with the Character and reset
on a fresh login. Pending godmode and the run speed multiplier survive export and adoption,
as they do for a cross-map teleport within one Shard. A real logout or connection loss clears them;
a refused Transfer or connection loss before adoption also clears them on the resident copy.
A Transfer departure keeps buyback while running the remaining departure cleanup, including pet
despawn. Both buyback tables travel with their keys intact. A Handoff or World Port in the same
World Session retains the ring, prices, timestamps, login origin, current slot, Item GUIDs and
paused Temporary Enchantments. Adoption replays the sold Items and ring fields. The source keeps
its rows until import is attested, then removes them without client destroy delivery. Refused
imports leave its copy intact. See [buyback storage](schema.md#buyback-modulesrcitemsbuybackrs).
A fresh login clears transported buyback before the client view is built, including after a
sessionless Transfer. Package relocation also discards buyback when it makes its source dormant.
Connection request limits start with the adopted connection state.

Realm-owned guild membership remains projected on the World Shards across Transfer. Actual
Character deletion changes it through the Realm directory; a Transfer cascade does not remove it.
Guild petitions and signatures remain on the Realm, while charter items travel in the inventory
manifest. A pending guild transaction refuses Transfer before freezing or exporting the Character;
its source must settle the Realm result and any refund first. Mail moves with its recipient, and
its timers resume after the Transfer settles. Item Text travels with its references and receives
new local ids; a missing text record refuses import. Incoming letters wait until the directory
names a settled World owner. Realm Auction Listings and bids stay on the Realm. Friends and ignores
travel with their owning Character; Transfer cleanup preserves other Characters' contacts that refer
to the mover on both source and destination. Remote names, presence and deletion tombstones use Realm
projections. See
[contacts across World Shards](architecture.md#contacts-across-world-shards). Native Groups use
Realm-owned membership with World Shard projections, restored independently of the manifest. Whispers and
`/who` use Realm queries; see [their delivery and snapshot limits](architecture.md#durable-state-and-extension-points).
The manifest does not make Shard-owned social or economic state shared. Transport attachment does
not survive a Transfer between World Shards. Sessionless Character Relocation does not use this
native World Session path.

## Package relocation

`native::package_relocation` uses the same Character manifest and Escrow ledger for a Package-owned
Character without a World Session. The Package requests an imported AreaTrigger crossing and polls
a retained result on the source. Dungeon entry first uses Realm Instance allocation; admission names
its request id so a different sessionless request cannot consume the reservation.

The source freezes and exports the Character in one transaction. The destination checks the Peer,
Package Account, map and admission reservation, then imports under an arrival fence. It stores the
exact Transfer and source in `game_package_arrival`. A refused import rolls back target writes and
restores the source body. Successful import confirms and deletes the source Character together with
queuing the Realm directory change. Directory settlement must name the target before the source
queues release. Release checks the stored arrival, clears Escrow and restores the body atomically.
Only its successful reply records `Arrived` on the source.

The three steps are [Peer Calls](architecture.md#peer-calls) of kind 13, `Transfer`, which carries
a crossing and the Package as its Traveller (`native/transfer_call.rs`). Kind 3 carried them before
ADR 0010 step 4.2: a Shard on that release still answers kind 3, and a crossing begun on kind 3
finishes on kind 13, because its target stored the same crossing in `game_package_arrival`. An
undelivered import, such as one sent to a Shard whose Module does not know kind 13, committed
nothing on its target. The source keeps the Character frozen and resends the import until it
lands, and the pending import refuses removing the target from the source's Peer Shards. An import
whose target will never run it is aborted only by the Operator ([Abandoning a Peer
Call](#abandoning-a-peer-call)).

Committed import cannot be cancelled. Directory and release refusals retain retries; timeout and
Host restart do not release the target fence or recreate the source. No Session copy, WorldPort
Handoff or client acknowledgement participates. Package Teardown waits for pending relocation even
when the Character has already left its source. Terminal results survive restart until consumed.

## Removing a Peer Shard

`operator_remove_peer_shard` refuses while this Shard holds unfinished Transfer or Package
relocation work involving the Shard. Retries keep their behaviour: a retry toward a Shard that is
being removed is not dropped, so removal could strand a Character behind a fence or a directory change.
The Refusal counts the pending items per stream.

The reducer counts these rows on the Shard where it runs:

- Transfer messages: World Session Peer Calls of kind 13 in `game_peer_call` and
  `game_peer_call_retry`, and the rows from before kind 13 in `game_native_transfer`,
  `game_native_transfer_moved`, `game_native_transfer_release`, `game_native_transfer_moved_retry`
  and `game_native_transfer_release_retry`. A row counts when it addresses the Shard or names it as
  the destination World Shard.
- Package relocation messages: Peer Calls of kind 13 and kind 3 in `game_peer_call` and
  `game_peer_call_retry`, and rows of `game_package_relocation_delivery` and
  `game_package_relocation_retry` queued before the Peer Call channel, counted the same way; the
  Realm directory message of a crossing toward the Shard counts too. Peer Calls of the Package
  creation and guild kinds do not block removal; a resend that falls due afterwards follows its
  kind's rule in [Peer Calls](architecture.md#peer-calls).
- Transfer arrivals: Handoffs in `game_native_handoff` whose `transfer_source` is the Shard and
  whose Transfer still fences them (a `game_transfer_in` row). The Shard still owes this Shard a
  release, and this Shard would refuse it once the Shard is removed.
- Package relocation arrivals: `game_package_arrival` rows whose `source` is the Shard.
- Mail Parcels: Peer Calls of the Mail kind to the Shard in `game_peer_call` and
  `game_peer_call_retry`, rows of `game_mail_forward` addressed to it from before the Peer Call
  channel, and rows of `game_mail_forward_retry` that would route to it now. On a World Shard every
  waiting parcel goes to its Realm Shard; on the Realm Shard a parcel goes to the World Shard its
  recipient's directory entry names. A parcel carries the Mail with its money and Item. A call to a
  Shard that never answers stays in `game_peer_call`, which no Operator reducer reaches, so the
  removal waits for it. A parcel kept because this Shard cannot read or send it blocks removal until
  an Operator resolves it ([Mail layout changes](danger-zones.md#mail-layout-changes)).
- Transfer departures: `game_transfer_departure` rows whose target is the Shard. Each is a source
  fence that only that Shard can settle, by answering `operator_resolve_transfer`.

- Auction work: on a World Shard, every open `game_auction_transaction` when the Shard is its Realm
  Shard, and the auction requests to it (Peer Calls of the Auction kind and rows of
  `game_realm_auction_request`); on the Realm Shard, the auction answers to it (Peer Calls of the
  Auction kind, rows of `game_world_auction_answer`, and `Deliver` rows of `game_auction_retry`).
  An open transaction holds a Character's copper or a listed Item and lands only through the
  Realm Shard.

Transfer and relocation messages start only on World Shards, so the Realm Shard has none to count;
it counts only Mail Parcels and auction answers. Yet the Realm Shard checks `is_peer` for the World
Shard when a directory move arrives (`idc_native_transfer_moved`, which both kind 13 `Moved` steps
also call), and it refuses the move of a Transfer whose target it no longer lists. Remove a World
Shard from every other World Shard first and from the Realm Shard last. If the Realm Shard lists the
target no more while a source World Shard still resends a move toward it, the source resends it with
the channel's backoff, at most 30 seconds apart, while its Character waits fenced on the target.
Recover by adding the target back on the Realm Shard with `operator_add_peer_shard`; the next retry
then lands.

The reducer cannot see work held on another Shard, such as a Package relocation whose dungeon
admission still waits on the Realm Instance allocator. A source fence (`game_transfer_out`) names
no target, so its departure row is what counts it; a fence the Operator reducer `begin_transfer`
made has no departure and is not counted. Check that the target holds no unreleased arrival
(`game_package_arrival`, `game_transfer_in`) before removing it from its last listing.

Peer Reports do not block removal. On the Realm Shard, removal drops the World Shard's
`game_peer_report_key` rows and its `game_peer_report_due` row, so the World Shard stops receiving
Group, guild and profile changes. Listing it again marks every key for it, and it receives the Realm
Shard's whole state in reports of at most 256 keys ([Peer Reports](architecture.md#peer-reports)).

## Abandoning a Peer Call

A Peer Call can wait forever: its target answers every send as Undelivered, for example because
its receiver panics on that payload. An Import waiting so keeps its Character frozen and refuses
removing the target, and a creation Request holds one of its Package's 64 request slots and refuses
Package Teardown. `operator_abandon_peer_call(retry_id)` gives such a call up.

1. On the sending Shard, find the call: `SELECT id, call FROM game_peer_call_retry`. The payload
   is raw bytes; the log names each failed send with its request or relocation id and Character,
   for example "Peer Call kind 13 (Import of Package relocation 41 of Character 9) to X
   undelivered".
2. Fix the target if you can. A call that then lands needs nothing more.
3. Before abandoning an Import, check that the target holds no `game_package_arrival` or
   `game_transfer_in` row for that relocation id. Such a row means an earlier send committed there,
   and aborting would leave the Character on both Shards.
4. Call `operator_abandon_peer_call` with the row's `id`. It applies the kind's rule for an abandoned
   call ([Peer Calls](architecture.md#peer-calls)) and deletes the row in one transaction:
   - An Import aborts, restores the source body and settles `Refused`. If the source no longer
     holds the Character row, it keeps the Escrow and the request `Pending` and logs an error.
   - A creation Request or Grant settles `Refused`, and the Grant releases its name on the Realm.
   - A creation Created settles `Created` on the World, but the Realm has no directory entry for the
     Character; run `operator_report_character_profiles` on the World once the Realm can run calls.
   - A guild Invitation is dropped; the next invitation change sends the Character's state again.
   - A World Shard's Character profiles call (kind 6) settles. Its deletions stay in
     `game_unconfirmed_deletion`; run `operator_report_character_profiles` on the World Shard once
     the Realm can run calls, and its full report carries them with the World Shard's Characters.
     The log names the deleted guids a call carries.

A Mail Parcel (kind 12) never waits in `game_peer_call_retry`: every outcome but Accepted puts it
in `game_mail_forward_retry`, which routes it again, so there is nothing to abandon.

Only a row of `game_peer_call_retry` qualifies. Its last send failed, so its target committed
nothing of it. A call in `game_peer_call` may be running on its target, so it cannot be abandoned;
wait for it to fail and appear in the retry table. A relocation Moved or Release, and a refused
creation Complete, refuse abandonment: they follow a step that committed, so they resend until
they land.

## A stuck Transfer

A Transfer is stuck when its Character waits behind the source fence (`game_transfer_out`) or the
arrival fence (`game_transfer_in`) and no message will move it. No step trusts the Operator's word
about another Shard: a reducer that settles a source fence asks the Shard that would hold the other
copy, and a hand step edits only routing, never a copy.

The source writes `game_transfer_departure` with its fence: the target, the Character, the time,
and for a World Session its connection and origin, for a Package the crossing its Import carried.
The ledger deletes the departure wherever it deletes the fence. The Transfer's result reducers never
fail after the host's check (`crate::peer::require_host_result`): a failed result reducer would
lose its call, so a step that cannot run logs an error with the Transfer id and keeps the fence and
the departure for the Operator.

### Noticing one

A Transfer settles in well under a second (89 ms for a Character near the Message Ceiling, 2 s for
forty at once). On each World Shard, list the departures older than a minute (`<now>` is the current
time in microseconds since the Unix epoch):

```sql
SELECT transfer_id, character_guid, target, created_micros FROM game_transfer_departure WHERE created_micros < <now> - 60000000;
```

For each one, its message, if any, is among `SELECT id, kind, payload FROM game_peer_call` and
`game_peer_call_retry`, or, for a Transfer begun before kind 13, in `game_native_transfer`
(`WHERE transfer_id = N`). After the source has finished, the Transfer waits as a kind 13 (or kind
3) Moved or Release in `game_peer_call_retry`, and the source logs each failed send, for example
"Peer Call kind 13 (Moved of Transfer 41 of Character 9) to X refused" with the reason.

### Asking the target

`operator_resolve_transfer(transfer_id)` runs on the source. It refuses unless the source holds the
fence and its departure, no message of the Transfer may still run on the target (an Import in
`game_peer_call` or its retry table, a World Session Import in `game_native_transfer` or a Package
Import in the tables from before the channel, or a question still unsettled), no question was
accepted in the last five minutes (`asked_micros` on the departure: its answer may still be on its
way), and the target is a Peer Shard. It asks the target over Peer Call kind 14, and the target
answers in the same transaction as it decides:

- **Held**: the target holds the arrival (`game_transfer_in`) for that Character, and its Handoff or
  Package arrival names the asking Shard as the source. The source confirms and finishes, deletes
  its copy and sends the directory move with the revision its Import carried; a Package's Moved and
  Release carry the stored crossing, so the target's arrival accepts the Release.
- **Never**: the target holds neither the arrival nor any copy of the Character. It writes
  `game_transfer_refusal` for the Transfer id, which refuses that Transfer's Import from then on,
  so the answer stays true. The source then turns the Character back: a World Session to its origin
  and closed, a Package Character to its body with the relocation `Refused`. Transfer ids come from
  the source's GUID range and are never reused, so the refusal row never expires.
- **Refused**: the target does not answer. The source keeps its fence and logs the reason, or notes
  that the Transfer had already settled when its question was refused, which is how a question that
  arrived after an earlier answer ended. The reasons are in the table.

A question or an answer the other Shard cannot run resends with the channel's backoff. A question
that is refused or abandoned lets the Operator ask again at once. Peer Calls of kind 14 do not
block removing a Peer Shard, but a departure whose target is the Shard does.

### What settles each state

No row deletes a fence or a copy. A source fence whose target never answers again (its database is
lost for good) cannot be settled here: the Character cannot be played and the target cannot be
removed until a developer acts ([ADR 0010](adr/0010-peer-call-channel.md#notes-for-later-steps)).

| Stuck state | How the Operator sees it | What settles it |
| --- | --- | --- |
| The source holds its fence and departure, and no message of the Transfer waits | The departure, and no message for it on the source | `operator_resolve_transfer(transfer_id)` on the source |
| The source holds its fence, and its Import waits for a target that is down | The departure and its Import | Bring the target back. A Package Import waiting in `game_peer_call_retry` can be abandoned ([Abandoning a Peer Call](#abandoning-a-peer-call)). A target that never returns: see above |
| The question is refused "caller is not a Peer Shard" | The source logs it; the target no longer lists the source | List the source on the target again (`operator_add_peer_shard`), then ask again |
| The question is refused for another reason: the target holds the Character outside this Transfer, or its arrival names another Character or source | The source logs the reason while it still holds its fence. A refusal logged as "refused after the Transfer settled" is not this row | No code path reaches it: a Character leaves the target only through the target's finish, which deletes its copy. Two copies then exist. Keep gameplay closed, leave the source fence, record the check's rows on all three Shards and report it; a developer settles it |
| The source holds a cross-Shard fence with no departure | `SELECT transfer_id FROM game_transfer_out WHERE cross_database = true` lists an id that `game_transfer_departure` lacks | A fence from before this release (no split Realm ran one) or one the Operator reducer `begin_transfer` made, which tests use to drive the ledger by hand. `begin_transfer` settles with its own reducers (`import_character_blob`, `confirm_import`, `finish_transfer`, `release_transfer`). Any other: leave it and report; the source cannot know its target, and asking the wrong Shard would make it answer "never" for a Transfer another Shard holds |
| The Realm Shard refuses the directory move "caller is not a Peer Shard" | The source logs "Peer Call kind 13 (Moved of Transfer N of Character G) to R refused: caller is not a Peer Shard" ("directory update waits: caller is not a Peer Shard" for a move queued before this release). The Realm Shard counts the source as a World Shard only while it lists it and the source is its default World Shard, owns a map or hosts an Instance (`directory::require_world`) | On the Realm Shard, list the source again if it is not listed. If it owns nothing now, for example after `operator_set_map_owner` moved its maps, make it an Instance host that takes no new Instances (`operator_set_instance_host(map, source, false)` for a dungeon map) until the move lands, then remove that entry |
| The Realm Shard refuses it: "Transfer target is not another Peer World Shard" | The same, with that reason | List the target again on the Realm Shard ([removing a Peer Shard](#removing-a-peer-shard)) |
| The Realm Shard refuses a Package move: "Realm does not own this Package Account" | The same, for a Package Moved | Only a hand edit of the Realm Shard's `game_package_account` reaches it: no code deletes that row without writing it again for the same Account. Keep gameplay closed and report it |
| The Realm Shard refuses it for a directory reason: "Character directory entry is missing", "Character directory revision is missing", "Character directory Account cannot change", "only the current World Shard can Transfer a Character directory entry", "Character directory holds a newer revision than this Transfer" | The same, with that reason. Only a hand edit of the Realm Shard's directory reaches these, because the source sends no directory change for a Character behind its fence | First confirm the move is still waiting: the source still logs "Peer Call kind 13 (Moved of Transfer N of Character G) … refused" ("directory update waits" for a move queued before this release); on the source `SELECT guid FROM game_character WHERE guid = G` and `SELECT transfer_id FROM game_transfer_out WHERE character_guid = G` return nothing; on the target `SELECT character_guid FROM game_transfer_in WHERE character_guid = G` returns G; on the Realm Shard `SELECT world FROM game_character_profile WHERE guid = G` names the source. Then on the Realm Shard run `operator_rearm_character_directory(G)`. It reads the World Shard and Account from that profile row and makes the directory name them at revision 0, so the source's next resend applies in full, World Session and Group projections included, and the release follows. It refuses when the directory already names another listed World Shard of the Realm, the shape of a move that finished before its profile came. Run by mistake on a finished move in another shape, it points the directory back at the old Shard: logins go there and the Realm refuses the new Shard's directory changes, but no copy moves. Keep that Character out of play and report it; a developer restores the row |
| A move or release resends while its Shard answers Undelivered | The source logs "Peer Call kind 13 (Moved of Transfer N of Character G) to X undelivered: unknown Peer Call kind 13" (or "Release of …"); that Shard runs an earlier release | Publish that Shard ([a Realm on two Module versions](#a-realm-on-two-module-versions)); the next resend lands. These steps cannot be abandoned |
| The target refuses the release | The source logs "Peer Call kind 13 (Release of Transfer N of Character G) to T refused" with the reason ("release waits" for a release queued before this release); the directory names the target, the target holds the arrival | The target no longer lists the source or names another Realm Shard: list them again, and the source's resend, which carries the stored Transfer, lands. No other refusal is reachable without a hand edit of the target's tables: the arrival, its Handoff or Package arrival, and the fence are written together and only the release deletes them. Do not release a fence by hand |

The check, on every World Shard, for Character G: `SELECT guid FROM game_character WHERE guid = G`,
`SELECT transfer_id FROM game_transfer_out WHERE character_guid = G` and
`SELECT transfer_id FROM game_transfer_in WHERE character_guid = G`. Exactly one Shard returns the
Character, no Shard returns a fence, and on the Realm Shard
`SELECT world FROM game_character_directory WHERE guid = G` names that Shard.

## Manifest discipline

- `transfer::is_in_transit` hides a Character with an Escrow row from by-guid lookups and refuses
  world entry. The rest and quest passes also skip it. Selection replies and profile reports
  leave it out of their directory changes, so only its Transfer moves its directory entry.
- Current manifests carry both buyback tables. Older manifests may omit them through the existing
  empty-table compatibility path; a fresh login then starts an empty ring. A World Port import
  requires buyback session state and refuses atomically when the source cannot provide it. An
  older destination refuses the new manifest tables. Update both Shards before moving active
  World Sessions. The Item row codecs in `transfer/legacy_item_rows.rs` remain unchanged.
- A table added to the manifest, a column added to a transported table or to `game_account`, or an
  enum variant a transported row uses makes an older target refuse Imports from a newer source. The
  refusal names what failed: `manifest mismatch` for a table, `cannot decode the arriving character
  row` or `cannot deserialize arriving rows` (or `arriving rows contain trailing bytes`) for a row,
  and `the Import's Account does not decode` for a Package Account. Nothing commits on the target
  and the Character turns back to its source. Transfers work again once every World Shard runs the
  new Module, so update them all before Transfers resume. A newer target still accepts older rows:
  `transfer/transport.rs` fills a shorter Character row with defaults, `legacy_item_rows` reads
  older Item rows, and a table in `TRANSFER_TABLES_OLD_BLOBS_MAY_LACK` arrives empty.
- Every Character-keyed table needs a `character_owned!` delete sweep and Transfer arm. The build
  derives `CHARACTER_OWNED_TABLES` from them, and the manifest tests refuse a missing arm. See
  [Module build](module-build.md).
- Package Teardown refuses while a Package Character has Escrow or a claimed Transfer Intent.
- The Architecture Tests in `module/src/tripwires.rs` enforce the raw-lookup exclusions.

Logout on a split Realm sends its completion packets only after the Realm Shard adopts the returning
World Session. The source refuses new selection requests while that Handoff is pending. This keeps
an immediate login from entering the old World Shard after the Realm has removed its away record.

Pending Auction payments also refuse Transfer and cross-map teleport until the outcome and any
refund settle. Active Realm Listings and bids stay on the Realm; their Auction Mail follows the
Character directory. See [Auctions across World Shards](architecture.md#auctions-across-world-shards).

Meeting Stone Queue state stays on the Realm during Transfer. A solo Seeker keeps its place while
its World Session moves. Matching uses current Realm presence and resumes when presence returns.
See [Meeting Stones across World Shards](architecture.md#meeting-stones-across-world-shards).
