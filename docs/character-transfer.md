# Character Transfer

A native teleport starts a Transfer when its destination belongs to a Peer World Shard.
A dungeon binding selects its hosting Shard, including a different Shard of the same map;
other destinations use map ownership. The source sends `SMSG_TRANSFER_PENDING` and `SMSG_NEW_WORLD`
first. It starts the Transfer at `MSG_MOVE_WORLDPORT_ACK`, while the client is behind its loading screen. A Shard without a role,
or a World Shard without map assignments, keeps the local world-port path.

`module/src/native/transfer.rs` drives the protocol through durable IDC outboxes and their
`on_result` reducers. `module/src/transfer/mod.rs` holds the Escrow ledger (`game_transfer_out`,
`game_transfer_in`), planners, Store traits and retained Operator reducers. `transport.rs` holds the
row manifest and BSATN encoding. `tests.rs` and `harness.rs` exercise the protocol against Fakes.

## Ordering and recovery

Each numbered step commits in one transaction. IDC delivers each call exactly once and durably
returns its result to the source. A process crash rolls back an incomplete transaction; committed
outboxes and results resume on restart. A timeout alone never releases cross-Shard Escrow.

1. The teleport saves its origin in the World Session and persists its destination in the Character.
   The live entity has already left the world. Connection loss before acknowledgement restores the
   origin for a remote destination and marks the Character offline on its source.
2. Acknowledgement leaves the World Session's world presence, cancels a pending cast, freezes the
   offline Character in source Escrow and queues one IDC batch. That batch contains all manifest
   rows, Account and Session copies, connection proof, Character guid and teleport counter. Its
   Transfer id comes from the source's GUID allocator, whose ranges are distinct across Shards.
   Before this transaction commits, the source remains the sole copy. After it commits, only the
   queued call's result may settle Escrow. The source silently drops requests while this connection
   has a pending departure.
3. The target requires a Peer World Shard that names its Realm Shard, checks map ownership and
   Account ownership, imports through the existing idempotent import code, and writes an Escrow-in
   receipt and a WorldPort Handoff. All of these commit together. A refusal rolls back everything.
   A committed target is fenced and cannot enter the world yet; the source remains fenced too.
4. On IDC success, the source records the import attestation and runs the existing finish cascade.
   Deleting its Character and queuing the Realm Shard update commit together. On IDC refusal, it
   releases only unconfirmed source Escrow, restores the origin and closes the World Session. The
   host saves the target's answer before it runs this result reducer, and a host that stops in
   between resends the same message, which the target answers from its stored outcome without
   importing again. A result reducer that cannot run a step keeps the Escrow ([a stuck
   Transfer](#a-stuck-transfer)).
   The target then has no copy. Source failure never assumes that a missing local receipt proves
   that the target failed.
5. The Realm Shard accepts an owner change only from the current directory owner, with a newer
   revision and the same Account. It updates the directory and the matching away World Session's
   `world` together. A move that the directory already shows succeeds without change. It refuses
   every other move, so the source keeps the target fenced and retries the same move.
   Each World Shard observes the arriving revision and advances its directory clock, so a round
   trip remains ordered even across different wall clocks. A closed or replaced World Session is
   not restored by a late update.
6. After the Realm Shard accepts, the source queues a target release. The target checks the exact
   Transfer, source and connection against its Handoff before clearing the arrival fence. The source
   writes the Handoff marker only after this release succeeds. Directory and release refusals retain
   their work in new outboxes for retry; they cannot roll back a committed import. There is now one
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

The Escrow reaper holds an unattested cross-Shard source. The normal success result confirms and
finishes it in one transaction, so the reaper cannot delete a native source without also retaining
its queued directory update. The target release works without adoption; an abandoned connection
cannot leave the Character permanently fenced. A release for a closed source connection also
removes the unused target Handoff.

## A Character too large to Transfer

A Transfer message carries the whole Character, so it can exceed the [Message
Ceiling](danger-zones.md#peer-message-ceiling). Mail is the store a player can grow: returned
letters reach a full mailbox. A Transfer measures the Character by exporting it as it would for the
Transfer, and keeps 64 KiB of the ceiling free for the Account, Session and proof it adds and for
rows the departure writes, such as a despawned pet's state. A verdict that the Character fits
answers the rest of its transaction, so every Gate of one teleport shares one export
(`native::measure_transfer`); a verdict that it is too large answers for five seconds, so a client
that repeats a request cannot make the Shard export it for every packet. A player who deletes
letters can travel again five seconds later; the Operator's `operator_delete_oldest_mail` drops the
verdict at once.

- **When the teleport is asked for.** The teleport Gate (`world::travel_gate`) measures any teleport
  whose destination is on another Shard, and an Instance portal measures before it asks the Realm
  for an Instance. One too large is refused before anything changes: the Character keeps its place,
  combat, duel, trade, Group, battleground and channels. A system message tells the player to delete
  mail or items, and the log names the Character and the size, for example "Character 9 stays on this
  Shard, its Transfer refused: a game_native_transfer message of 1000000 bytes exceeds the 983040
  bytes allowed between Shards". An AreaTrigger then answers "Unable to travel there"; an accepted
  summon is refused with the message, keeps the World Session, and keeps its Summon Offer, so the
  player can accept again within its lifetime after deleting mail.
- **When it grew before the acknowledgement.** At acknowledgement the source departs and checks the
  real Escrow message. One over the ceiling is not sent: the source aborts the Escrow, restores the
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

The three steps are [Peer Calls](architecture.md#peer-calls) of one kind. An undelivered import,
such as one sent to a Shard that still runs a Module without `idc_peer_call`, committed nothing on
its target. The source keeps the Character frozen and resends the import until it lands, and the
pending import refuses removing the target from the source's Peer Shards. An import whose target
will never run it is aborted only by the Operator ([Abandoning a Peer
Call](#abandoning-a-peer-call)).

Committed import cannot be cancelled. Directory and release refusals retain retries; timeout and
Host restart do not release the target fence or recreate the source. No Session copy, WorldPort
Handoff or client acknowledgement participates. Package Teardown waits for pending relocation even
when the Character has already left its source. Terminal results survive restart until consumed.

## Removing a Peer Shard

`operator_remove_peer_shard` refuses while this Shard holds unfinished Transfer or Package
relocation work involving the Shard. Retries keep their behaviour: a retry toward a Shard that is
being removed is not dropped, so removal could strand a Character in Escrow or a directory change.
The Refusal counts the pending items per stream.

The reducer counts these rows on the Shard where it runs:

- Transfer messages: `game_native_transfer`, `game_native_transfer_moved`,
  `game_native_transfer_release` and the retry rows `game_native_transfer_moved_retry` and
  `game_native_transfer_release_retry`. A row counts when it addresses the Shard or names it as the
  destination World Shard.
- Package relocation messages: Peer Calls of the Package relocation kind in `game_peer_call` and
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

Transfer and relocation messages start only on World Shards, so the Realm Shard has none to
count; it counts only Mail Parcels. Yet the Realm Shard checks `is_peer` for the World Shard when a
directory move arrives (`idc_native_transfer_moved`, which the relocation `Moved` message also
calls), and it refuses the move of a Transfer whose target it no longer lists. Remove a World Shard
from every other World Shard first and from the Realm Shard last. If the Realm Shard lists the
target no more while a source World Shard still retries a move toward it, the source retries every
30 seconds with its Character in Escrow and fenced on the target. Recover by adding the target
back on the Realm Shard with `operator_add_peer_shard`; the next retry then lands.

The reducer cannot see work held on another Shard, such as a Package relocation whose dungeon
admission still waits on the Realm Instance allocator. Escrow rows (`game_transfer_out`) name no
target Shard, so they are not counted; each unfinished Transfer step has a message row that is.
Check that the target holds no unreleased arrival (`game_package_arrival`, `game_transfer_in`)
before removing it from its last listing.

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
   for example "Peer Call kind 3 (Import of Package relocation 41 of Character 9) to X undelivered".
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

A Transfer is stuck when a Character waits in Escrow or behind an arrival fence and no message will
move it. No step trusts the Operator's word about the other Shard: a reducer that settles an Escrow
asks the Shard that would hold the other copy, and a step no Shard can check is done by hand with
gameplay closed.

The source writes `game_transfer_departure` with its Escrow: the target, the Character, and for a
World Session its connection and origin. It deletes the row with the Escrow. The Transfer's result
reducers never fail after the host's check (`crate::peer::require_host_result`): a step that cannot
run logs an error with the Transfer id and keeps the Escrow, because a failed result reducer loses
its call, and with it the only message that would settle the Transfer.

`operator_resolve_transfer(transfer_id)` runs on the source. It refuses unless the source holds a
cross-Shard Escrow and its departure row, no message of the Transfer may still run on the target
(the native Import in `game_native_transfer`, a Package Import in `game_peer_call` or its retry
table, or an earlier question), and the target is a Peer Shard. It then asks the target over Peer
Call kind 14, and the target answers in the same transaction as it decides:

- **Held**: the target holds the Transfer's arrival (`game_transfer_in`). The source confirms and
  finishes the Transfer, deletes its copy and sends the directory move; the Transfer goes on as if
  its Import had answered.
- **Never**: the target holds neither the arrival nor any copy of the Character. It writes
  `game_transfer_refusal` for the Transfer id, and from then on refuses that Transfer's Import, so
  the answer stays true. The source aborts the Escrow and turns the Character back: a World Session
  to its origin and closed, a Package Character to its body with the relocation `Refused`. Transfer
  ids come from the source's GUID range and are never reused, so the refusal row never expires.
- **Neither**: the target holds the Character outside this Transfer, or the arrival names another
  Character. It refuses the question and the source logs it. Settle that by hand.

| Stuck state | How the Operator sees it | What settles it |
| --- | --- | --- |
| The source holds an Escrow, and no message of the Transfer waits | On the source: a row in `game_transfer_out` with `cross_database = true` and its `game_transfer_departure` row, and none in `game_native_transfer`; for a Package, no kind 3 Import in `game_peer_call` or `game_peer_call_retry` | `operator_resolve_transfer(transfer_id)` on the source |
| The source holds an Escrow, and its Import waits for a target that is down | The same rows, and the Import still queued | Bring the target back; a Package Import that waits to resend can be abandoned ([Abandoning a Peer Call](#abandoning-a-peer-call)) |
| The source holds an Escrow without a departure row | A Transfer that began before this release; no split Realm ran one | By hand: on the target, look for `game_transfer_in` and `game_character` of the guid. If it holds the arrival, run `confirm_import` and `finish_transfer` on the source, then settle the directory as in the next row. If it holds nothing, delete the source's `game_transfer_out` row and move the Character with the Operator reducers |
| The Realm Shard refuses the directory move | The source logs "Transfer N directory update waits: reason" and keeps a `game_native_transfer_moved_retry` row, or a kind 3 Moved in `game_peer_call_retry`; the source holds no copy, the target holds a fenced arrival, the directory names the source | For "Transfer target is not another Peer World Shard": add the target back on the Realm Shard ([removing a Peer Shard](#removing-a-peer-shard)). For any other reason, by hand: check that the target holds the arrival and the source holds no copy, then on the Realm Shard set the Character's `game_character_directory.world` and `game_character_directory_version.world` to the target. The next resend then answers as already applied, and the release follows |
| The target refuses the release | The source logs "Transfer N release waits: reason" and keeps a `game_native_transfer_release_retry` row, or a kind 3 Release in `game_peer_call_retry`; the directory names the target, the target holds a fenced arrival | By hand: check that the directory names the target and the source holds no copy, then on the target run `release_transfer(transfer_id, {"guid":0,"ownership":null})` and delete the Transfer's `game_native_handoff` row. The next resend then finds the Transfer released and answers Ok |

Peer Calls of kind 14 do not block removing a Peer Shard: a question or answer that never runs
changes nothing, and asking again gives the same answer.

## Manifest discipline

- `transfer::is_in_transit` hides a Character with an Escrow row from by-guid lookups and refuses
  world entry. The rest and quest passes also skip it. Selection replies and profile reports
  leave it out of their directory changes, so only its Transfer moves its directory entry.
- Current manifests carry both buyback tables. Older manifests may omit them through the existing
  empty-table compatibility path; a fresh login then starts an empty ring. A World Port import
  requires buyback session state and refuses atomically when the source cannot provide it. An
  older destination refuses the new manifest tables. Update both Shards before moving active
  World Sessions. The Item row codecs in `transfer/legacy_item_rows.rs` remain unchanged.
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
