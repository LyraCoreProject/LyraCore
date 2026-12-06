# 0010. Cross-Shard calls share a Peer Call channel

Accepted, 2026-11-30. The maintainer accepted every decision as written: decisions 1 to 9 and 11
are adopted, and decision 10 rejects a shared payment saga. Decision 11 includes the Operator
migration reducers, so splitting a populated Realm in place needs its own reviewed migration.

A Realm with a Realm Shard and World Shards calls between Shards through SpacetimeDB outbox tables
and `idc_` reducers ([architecture](../architecture.md#world-sessions-and-communication)). Each
feature declares its own outbox, receiver, result reducer and retry table. This record moves most
of them onto two shared tables and deletes the dead ones. [Steps](#steps) names the decisions each
pull request needs.

No split Realm is deployed. [Native operations](../native-operations.md) says "A Realm runs one
Native Host and one Shard", and `deploy/systemd/` holds one unit. Each send path below writes only
when the Shard has a Shard role, or for the hello when it lists a Peer Shard. On a deployed Realm
these tables should therefore be empty; count them before any publish that drops one.

## Facts checked at `66def171d`

The cross-Shard files are unchanged since `0bad76bbd`, where the review ran. "The layer" below is
`peer.rs` and `native/{transfer, package_relocation, package_creation, package_guild, realm_party,
realm_party/package, realm_guild, directory, realm_shard, realm_mail, realm_auction, realm_petition,
realm_communication, instance_shard, instance_reset, replacement, handoff, package_actor,
instance_allocation, character_names}.rs`.

| Claim | Result |
| --- | --- |
| No split Realm is deployed | Confirmed, as above |
| Layer size: about 15.9k lines in 20 files, about 88 tables | Not reproduced. `peer.rs` and the 20 cross-Shard files in `module/src/native/` hold 12,635 lines and 89 tables. `transfer/mod.rs` and `transfer/transport.rs` hold 2,193 more |
| 35 outbox tables, 35 `idc_` reducers, about 25 `on_result` reducers | Confirmed: 35, 35 and 25 |
| 5,331 generated lines | Confirmed, `module/src/remote_bindings/peer/mod.rs` |
| 14 `*_retry` schedule tables | 13 tables are named `_retry`. A 14th retry schedule, `game_world_session_owed_end`, resends. ADR 0008 counted twelve |
| The three Package features use one outbox, receiver, `Message` enum and retry table each | Confirmed: `package_relocation.rs:75-98`, `package_creation.rs:63-87`, `package_guild.rs:48-70` |
| `idc_realm_party_command` multiplexes several features | Confirmed: Package commands, Instance resets, Meeting Stones, Realm chat and Group requests (`realm_party.rs:520-623`) |
| About ten outboxes are a bare `Vec<u8>` plus target | Confirmed: eleven |
| The Group, guild and profile retries are the same code, uncapped and uncoalesced | Confirmed: `realm_party.rs:1220-1246`, `realm_guild.rs:821-847`, `directory.rs:568-594`. Each refusal adds a row that resends after 1 s while the target is a Peer Shard |
| Transfer and Package relocation implement Import, Moved, Release twice | Confirmed. `package_relocation.rs:474` calls `idc_native_transfer_moved` as a plain function |
| `game_character_directory_update` and `game_selection_reply` have no inserter | Confirmed: nothing inserts either, and no test or script names their receivers |
| The legacy profile decode is migration-only | Wrong, found in step 0. The bare `Vec<CharacterProfile>` decode in `idc_character_profiles` is live: `send_changes` (`directory.rs:304`) and `publish_profiles` (`:534`) still send that layout, and only `report_characters` sends a `ProfileReport`. A second fallback exists: `instance_shard.rs:43-71` decoded two older admission layouts, and the party leg decoded a bare snapshot, three in all |
| The Operator migration reducers serve split Realms that do not exist | Partly wrong. They also split a populated single-Shard Realm in place. Native Host checks call them: `operator_import_guild` in `realm_guild.py` and as a fixture in `package_deletion.py`, plus `realm_petition.py:66` and `instance_allocation.py:91`. `realm_auction.py:107` called one at `66def171d`; it no longer does |
| 12 `#[default]` columns for rows from before | Confirmed: `transfer.rs:57`, `realm_shard.rs:34-40,99`, `replacement.rs:63-66`, `handoff.rs:27-35`. The newest came in `41de8ceb0`, on 2026-11-25 |
| The Realm keeps per-Character facts in three tables fed by three separate outboxes | Confirmed: `game_character_profile`, `game_party_character`, `game_guild_character`. The guild row embeds the Group row's `PartyCharacter` |
| `game_auction_transaction` and `game_guild_transaction` share the payment-saga shape | Confirmed in shape. Their keys, answers and after-settlement work differ ([decision 10](#10-no-shared-payment-saga)) |
| SpacetimeDB 2.14.0 can drop an empty table | Confirmed, with a cost that ADR 0008 did not know about ([delivery](#how-2140-delivers-an-outbox)) |

## How 2.14.0 delivers an outbox

From the `spacetimedb-*-2.14.0` crates under `~/.cargo/registry/src/`:

- A delivery stream is one outbox table and one target identity. The constraint is
  `st_outbound_stream_outbox_table_id_target_identity_key`.
- A stream has one message in flight. It waits through delivery, the receiver's commit and
  durability, the `on_result` transaction and cleanup before the next one starts ("TODO(idc):
  Support pipelining", `core/src/host/idc/streams.rs`). Streams run in parallel, up to 64 messages
  in flight per sending Shard (`idc_actor.rs`, `MAX_IN_FLIGHT_MESSAGES`).
- The receiver runs sequence numbers in order and replays a stored outcome for a duplicate
  (`module_host.rs`, `check_idc_stream_seq`). Delivery is exactly once and ordered per stream.
- When no outcome arrives, the host resends the same sequence. Backoff starts at 100 ms and doubles
  to 30 s, and it blocks only that stream. The Module never sees this.
- `on_result` receives `Err(text)` when the receiver's reducer returns an error or panics, when it
  exceeds its budget, and when the reducer does not exist or its signature hash differs
  (`IdcTerminalError`). The stream then moves on.
- Dropping a table is allowed when the table is empty (`engine/src/update.rs:265-280`). The plan
  then includes `DisconnectAllUsers` (`schema/src/auto_migrate.rs:726-731`), which makes it a
  client-breaking plan (`:61-69`). A publish without the break-clients acknowledgement refuses it
  (`:103-115`). An accepted one disconnects every connected client
  (`core/src/host/host_controller.rs:1650-1665`).
- An outbox table cannot become a plain table. Removing outbox metadata needs a manual migration
  (`auto_migrate.rs:808-816`). An old outbox is either dropped or kept with its `idc_` reducer.

## Inventory

Checked again for step 2 at `b0585a9df` (the request, reply and saga rows; the other tables are as
checked at `66def171d`). Fate refers to the steps. "Error policy" is what the sender does with `Err` today. R is the Realm
Shard and W a World Shard. Lines refer to `module/src/native/`; a bare `:line` is in the file named
first in its row. The Ownership moves rows give lines as of step 4.3.

### Request, apply, reply

| Outbox | Receiver | `on_result` | Error policy | Retry or deadline | Fate |
| --- | --- | --- | --- | --- | --- |
| `game_realm_party_command` `realm_party.rs:478` | `:542` | `:647` | Replay the refusal, or "Party request unavailable", while the connection still holds the Character; on success, Invite and Raid Convert send the Success packet; a Package command only logs. The lane also carries Realm chat (party, raid, guild and officer), Meeting Stones, the first leg of an Instance reset and Package Group commands | none | Call, step 2 |
| `game_realm_guild_command` `realm_guild.rs:364` | `:442` | `:536` | Replay the refusal. A guild transaction settles: a refused Payment refunds and deletes its charter, a refused Close or Reconcile resends every 1 s with no end and no Peer Shard check, and a Verify refused `ABSENT` deletes the charter | `game_guild_transaction_retry` `realm_petition.rs:76` | Call, step 2 |
| `game_realm_communication_request` `realm_communication.rs:176` | `:227` | `:509` | Tell the player unavailable | deadline `game_realm_query` `:186`, 15 s | Call, step 2 |
| `game_world_query` `realm_communication.rs:204`, to every World Shard | `:283` | `:500` | Fail the query | same deadline | Call, step 2 |
| `game_realm_auction_request` `realm_auction.rs:113` | `:496` | `:741` | Refund, return a listed Item by Mail, and replay the refusal | `game_auction_retry` `:145`, Settle | Call, step 2 |
| `game_realm_instance_entry` `instance_shard.rs:71` | `:215` | `:452` | Finish the entry refused | deadline `game_instance_entry` `:54`, 60 s | Call, step 2 |
| `game_world_instance_entry` `instance_shard.rs:202` | `:290` | `:430` | Answer the source with the error | none | Call, step 2 |
| `game_world_instance_reset` `instance_reset.rs:141` | `:166` | `:217` | Answer the source with no result | none | Call, step 2 |
| `game_mail_forward` `realm_mail.rs:19`, World to Realm and Realm to World, with no reply | `:125` | `:151` | Route again after 1 s, with no end. The Realm drops a letter to a deleted recipient, with what it carries, when no Character sent it, when it is a Returned Mail or when it is a COD payment | `game_mail_forward_retry` `:29` | Call, step 2.1 |
| `game_package_creation_delivery` `package_creation.rs:70` | `:285` | `:394` | Request and Grant refuse; Created and Complete resend after 1 s | `game_package_creation_retry` `:80` | Call, step 1 |
| `game_package_guild_delivery` `package_guild.rs:53` | `:273` | `:317` | Request logs; Invitation resends after 1 s | `game_package_guild_retry` `:63` | Call, step 1 |
| `game_world_delivery` `realm_communication.rs:550` | `:626` | `:665` | Route again after a delay until the deadline. Guild replies and auction notices ride it | deadline `game_realm_delivery` `:540`, `game_realm_delivery_retry` `:561` | Stays |

### Saga answer legs

Only the auction answer carries value: the auction transaction on the World Shard holds the copper
until it lands. The other three answer a request that a deadline settles.

| Outbox | Receiver | `on_result` | Error policy | Fate |
| --- | --- | --- | --- | --- |
| `game_world_auction_answer` `realm_auction.rs:126` | `:671` | `:830` | Resend every 1 s through `game_auction_retry`, with no end, also for a refusal that always recurs. A Quote answer queues a second request, the Cancel, under the same operation. Auction Notices (outbid, won, sold) ride `game_world_delivery` (`:873-899`) and stay | Call, step 2 |
| `game_instance_entry_answer` `instance_shard.rs:269` | `:465` | none | none | Call, step 2 |
| `game_instance_reset_result` `instance_reset.rs:152` | `:232` | none | none | Call, step 2 |
| `game_world_query_answer` `realm_communication.rs:215` | `:338` | none | none. Its list of Who matches has no bound | Call, step 2 |

### Versioned reports and projections

| Outbox | Direction | Receiver | `on_result` | Retry | Fate |
| --- | --- | --- | --- | --- | --- |
| `game_party_presence` `realm_party.rs:338` | W to R | `:397` | none | none | Report, step 3 |
| `game_realm_guild_presence` `realm_guild.rs:121` | W to R | `:250` | none | none | Report, step 3 |
| `game_world_party_update` `realm_party.rs:678` | R to W | `:798` | `:1220` | `game_party_projection_retry` `:1198` | Report, step 3 |
| `game_world_guild_update` `realm_guild.rs:549` | R to W | `:602` | `:821` | `game_guild_projection_retry` `:801` | Report, step 3 |
| `game_character_profiles` `directory.rs:445` | both | `:478` | `:568` | `game_character_profiles_retry` `:455` | R to W: Report, step 3. W to R: Call, step 3 |
| `game_character_directory_update` `directory.rs:240` | W to R | `:414` | none | none | Delete, step 0 |

### Ownership moves

| Outbox | Direction | Receiver | `on_result` | Retry | Fate |
| --- | --- | --- | --- | --- | --- |
| `game_native_transfer` `transfer.rs:190` | W to W | `:503` | `:668` | none: abort and disconnect | Kind 13 since step 4.3, which keeps this outbox only to drain |
| `game_native_transfer_moved` `transfer.rs:651` | W to R | `:943` | `:1218` | `game_native_transfer_moved_retry` `:983`, resent as kind 13 | Kind 13 since step 4.3, which keeps this outbox only to drain |
| `game_native_transfer_release` `transfer.rs:1032` | W to W | `:1239` | `:1331` | `game_native_transfer_release_retry` `:1005`, resent as kind 13 | Kind 13 since step 4.3, which keeps this outbox only to drain |
| `game_package_relocation_delivery` `package_relocation.rs:146` | W to W, W to R | `:649` | `:758` | `game_package_relocation_retry` `:156` | Kind 3 since step 1, which keeps this outbox only to drain; kind 13 since step 4.2, which keeps kind 3 only to drain |

### Session control

| Outbox | Direction | Receiver | `on_result` | Retry or deadline | Fate |
| --- | --- | --- | --- | --- | --- |
| `game_peer_hello` `peer.rs:37` | any | `peer.rs:29` | `peer.rs:47` | none | Stays |
| `game_selection_request` `realm_shard.rs:88` | R to W | `:360` | `:131` | deadline `game_pending_selection` `:767` | Stays |
| `game_world_entry` `realm_shard.rs:172` | R to W | `:424` | `:261` | same deadline | Stays |
| `game_account_update` `realm_shard.rs:316` | R to W | `:465` | none | none | Stays |
| `game_selection_result` `realm_shard.rs:475` | W to R | `:617` | none | none | Stays |
| `game_return_to_selection` `realm_shard.rs:491` | W to R | `:646` | `:557` | none | Stays |
| `game_world_session_closed` `realm_shard.rs:572` | W to R | `:689` | none | none | Stays |
| `game_world_session_end` `replacement.rs:22` | R to W | `:414` | `:298` | deadline `game_world_session_end_retry` `:35`; resend `game_world_session_owed_end` `:51` | Stays |
| `game_selection_reply` `realm_shard.rs:1106` | W to R | `:1132` | none | none | Delete, step 0 |

## Decisions

### 1. One Peer Call channel

```rust
#[table(accessor = game_peer_call, outbox(remote::idc_peer_call))]
pub struct PeerCall {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    #[target]
    pub database: remote::Identity,
    pub kind: u16,
    pub payload: Vec<u8>,
    /// Earlier failed sends of this call; it sets the next resend's wait.
    pub attempt: u32,
}

#[reducer]
pub fn idc_peer_call(
    ctx: &ReducerContext,
    kind: u16,
    payload: Vec<u8>,
    attempt: u32,
) -> Result<(), String>;

#[reducer(on_result(game_peer_call))]
pub fn peer_call_answered(ctx: &ReducerContext, call: PeerCall, result: Result<(), String>);

#[table(accessor = game_peer_call_retry, scheduled(retry_peer_call))]
pub struct PeerCallRetry {
    #[primary_key]
    #[auto_inc]
    pub id: u64,
    pub scheduled_at: ScheduleAt,
    pub call: PeerCall,
}
```

Amended in step 1 ([#1471](https://github.com/LyraCoreProject/LyraCore/pull/1471)): the resend
count is `PeerCall.attempt`, not a field of `PeerCallRetry`. A retry row is deleted when it fires,
and `on_result` receives only the outbox row, so only the call can carry the count across a resend.
Every column of an outbox row except its key and target is an argument of the receiver, so the
receiver takes `attempt` and ignores it.

`native/peer_call.rs` owns `enum CallKind` and two exhaustive matches. One turns a kind into the
feature's `apply`; the other turns a kind and its outcome into the feature's response. A feature
keeps its Gates, payload types and policy in its own file and exposes those two functions. The
retry table holds one row type, so it replaces the per-feature delivery retries. The tables and
reducers are declared by hand, so `module/build.rs` still finds them.

### 2. What moves and what stays

The Fate column of the inventory gives the answer per table. Session control stays. Its six World
Session tables carry World Session cryptography and Handoff markers, and a login should not queue
behind other traffic. `game_peer_hello` confirms a listing before any other call can pass
`is_peer`. World Session end stays: its owed end counts one outbox row id (`sent`) against a
90-second bound. `game_world_delivery` stays: it is already the Realm-to-World delivery lane, with
its own deadline and rerouting retry. Realm chat and the guild events every member gets alike go
beside it, as one `game_world_fan_out` row per World Shard, since the follow-up to step 2. Transfer moves
only with [decision 8](#8-one-transfer-saga).

### 3. Two channel tables, by head-of-line cost

Each outbox table is one ordered lane per target, with one message in flight. Merging N tables into
one serializes their traffic to a Peer Shard. Every message then waits for the previous one's full
round trip, and a lost delivery stalls the whole lane for up to 30 s. Two tables are therefore
proposed instead of one:

- `game_peer_call` carries commands, answers and saga legs. Each is small, and a player or a saga
  waits for it.
- `game_peer_report`, with `idc_peer_report`, carries [Peer
  Reports](#7-level-triggered-peer-reports). A report can be large, and at most one is in flight per
  Peer Shard, so it never delays a command by more than its own slot in another lane.

Both receivers call the same dispatcher. Whether two outbox tables may name one remote reducer is
not settled here, so each table has its own receiver. The alternative is one table, with large
reports delaying commands behind them.

### 4. Payload: a kind number and BSATN bytes

The kind is a `u16` with explicit discriminants that are never reused. The payload is the BSATN of
that kind's own `SpacetimeType`. A typed enum argument would change the reducer's signature hash
whenever any kind changed. During a publish, every call between Shards of different Module versions
would then fail as a signature mismatch. Bytes keep the signature fixed. A kind's layout change
takes a new kind number, and the old kind's arm stays until its rows drain. That replaces the
fallback decode at `directory.rs:461-468`, which [step 3](#steps) removes with the bare-list senders.

Amended in step 1:

- In 2.14.0 the signature hash covers parameter names and order, their types, and both return
  types (`spacetimedb-schema-2.14.0/src/def.rs:2486-2494`). `kind`, `payload`, `attempt` and
  `Result<(), String>` are therefore frozen; even renaming a parameter breaks every call between
  Module versions. A unit test in `peer_call.rs` pins the parameter names and types.
- When a kind needs a new number: appending a variant to its message enum needs none, because an
  older receiver returns a decode error, so the call is Undelivered and resends until that Shard is
  published. Changing the fields of an existing variant, or of any type nested in it, needs a new
  number. A unit test pins each kind's payload layout.
- The payload decodes strictly. `bsatn::from_slice` ignores trailing bytes, so a longer layout under
  an old kind would otherwise decode silently on an older Module.

### 5. Accepted, Refused, Undelivered

The receiver's dispatcher returns a feature Gate's error as `peer_refusal:` followed by the reason.
The reason may itself be a `native_reply:` envelope that `rollback::replies_in` reads. The sender
classifies each result:

- Accepted is `Ok(())`.
- Refused is an `Err` that starts with `peer_refusal:`. It goes to the kind's refusal arm, which
  does what today's `on_result` does.
- Undelivered is any other `Err`: an unknown kind or undecodable payload from the dispatcher of an
  older Module, a missing reducer, a signature mismatch, a panic or an exhausted budget. The
  receiver committed nothing. Kinds that answer a waiting player take today's error path, which is
  safe because nothing committed: party, guild and Realm communication commands, auction requests,
  Instance entry and reset, and the Transfer Import. Every other kind resends from
  `game_peer_call_retry`, starting at 1 s and doubling to 30 s, while the target is a Peer Shard.
  For the Package creation Request and Grant and the Package relocation Import, this changes
  behaviour: an older peer no longer records a permanent `Refused` for a Package.

Amended in step 1:

- A caller that is not a Peer Shard is Refused, not Undelivered: the target ran the dispatcher and
  decided. This keeps today's result for a target that does not list the caller.
- The Package guild Request is dropped when Undelivered, as a refused one is. It is a guild
  command, and a resend could overtake the Character's later command.
- The result and retry reducers never fail on stored data. The host deletes a call whose
  `on_result` fails (`idc_actor.rs:793-806`), and the scheduler deletes a one-shot row whose reducer
  fails (`scheduler.rs:770-777`), so a failure there loses the call. Each such path logs an error
  and settles by a safe rule ([Peer Calls](../architecture.md#peer-calls)).
- `operator_abandon_peer_call` gives up a call in `game_peer_call_retry` that will never land, by
  the kind's target-removed rule ([Abandoning a Peer
  Call](../character-transfer.md#abandoning-a-peer-call)).

A lost delivery never reaches the Module, because the host resends it.
`operator_remove_peer_shard` counts channel and retry rows by kind, as it counts Transfer and
Package relocation rows today (`peer.rs:80-148`).

Amended for step 2 (accepted 2026-12-02):

- Each feature is one kind with a message enum. The numbers are fixed: 7 Party, 8 Guild,
  9 Communication, 10 Auction, 11 Instance, 12 Mail.
- `operator_remove_peer_shard` counts only the work that removal would strand, per kind: Package
  relocation calls (step 1), Mail Parcels toward the Shard (step 2.1: unsettled kind 12 calls, rows
  of `game_mail_forward` addressed to it, and parcels in `game_mail_forward_retry` that would route
  to it), auction transactions (step 2.4) and guild transactions (step 2.5). Every other kind
  settles by its own rule. Before step 2.1 it counted Transfer and Package relocation work only.
- A Mail Parcel is never resent to the same Shard, because its recipient may have moved: every
  outcome but Accepted puts it back in `game_mail_forward_retry`, which routes it again after an
  eighth of its Mail's age, at least 1 s and at most 30 s. The age needs no column, so a waiting
  parcel costs the shared lane one attempt every 30 s at most once its Mail is four minutes old. A
  parcel is never sent to a Shard that is not a Peer Shard. That retry reducer never fails on a
  stored parcel; one it cannot read or send is kept and logged every minute.
- The auction answer resends on Refused as well as Undelivered, and `operator_abandon_peer_call`
  refuses it. The World Shard accepts every answer it can decode, a duplicate or one whose
  transaction has settled included, so a call that resends forever is a layout mismatch that a
  publish cures.
- A World Shard's Who answer holds at most one client reply's worth of matches and the total count,
  and the Realm Shard sums the counts.
- An auction request (step 2.4) is never resent: Refused and Undelivered both refund, because
  the Realm Shard committed nothing. Its answer resends on Refused and Undelivered and cannot be
  abandoned; the World Shard accepts every answer it can decode, so a Refused answer is a layout
  or listing mismatch that a publish cures. A page commits nothing and is not resent, and a World
  Session has one list request in flight. `game_auction_retry` keeps only `Settle`; its
  `Deliver` variant stays until publish B. Auction work toward a Shard refuses its removal.
- A guild command (step 2.5) is never resent, nor is a Payment or a TurnIn: one that is not
  Accepted committed nothing on the Realm Shard, so a Payment (a charter or an emblem) refunds and
  a charter purchase deletes its charter, and a TurnIn keeps its charter. A charter's Close or
  Reconcile that is Refused or Undelivered resends on the channel's backoff while the Realm Shard is
  a Peer Shard; an abandoned one settles. Each transaction step carries the id its row stores, never an outbox row id.
  `game_guild_transaction_retry` keeps only refunds into a full purse. Guild work toward a Shard
  refuses its removal.
- Group requests, Realm chat lines, Meeting Stone requests, the first leg of an Instance reset and
  Package Group commands (step 2.6) are never resent: a resent command could overtake a later one.
  Accepted sends the Success packet of an Invite or a Raid Convert; Refused replays the Refusal;
  Undelivered gives the kind's unavailable notice; a Package command logs and drops. Chat stays on
  the shared lane, in order with Group commands. A Group member who is not its leader resets
  nothing and hears nothing, as in vmangos (`MiscHandler.cpp:1157` at d9173eca).
- Instance entry and reset (step 2.3) resend nothing: a player waits on each, so a call that is
  not Accepted ends the entry refused, answers the admission's source with the reason, or answers a
  reset target unavailable at once; an entry answer or a reset result is left to its deadline.
- Realm communication (step 2.2) resends nothing: each of its messages is a read. A World Shard
  whose query is Refused or Undelivered drops out at once, and the reply comes from the Shards that
  answered; only a `/who` that no Shard answered tells the player it failed. A whisper goes to the
  one World Shard where the Realm Shard's Character names and World Sessions place its target; a
  target they know offline gets "no player named" with no query, and only a name not reported yet
  asks every World Shard.

### 6. Upgrade: keep, drain, drop

For a split Realm, each step ships in two publishes.

- Publish A sends only through the channel. It keeps every old outbox, receiver, `on_result` and
  retry reducer, so rows queued before it still deliver and settle.
- Publish B follows once `SELECT COUNT(*) AS n FROM <table>` returns zero for each old table on every Shard. It drops
  those tables and reducers. This is a client-breaking publish.

On a Realm without a Shard role the old tables are never written, so A and B are one publish. That
publish still drops tables. Batch the drops of several steps into one publish, with gameplay closed.

### 7. Level-triggered Peer Reports

Today `realm_party::publish`, `realm_guild::publish` and `directory::publish_profiles` insert one
snapshot per change per World Shard. A refusal then resends that stale snapshot every second.

Proposed: a change marks keys in `game_peer_report_key` for every World Shard. The key is
`(world, Group | Group Character | Guild | guild membership | profile)`, with the id of the report
that covers it, or 0 for none. `game_peer_report_due`, one scheduled row per Peer Shard, holds the
report in flight, the next attempt and the Group event mark that World Shard has accepted.

When nothing is in flight, the Shard builds one report from current state for all keys of that
World Shard. The report carries one `directory::revision`, the current roster, guild and profile
rows, and unexpired Group events after the accepted mark. Accepted deletes the keys the report
covered; a key that changed meanwhile has been reset to 0 and stays. Refused or Undelivered resets
the covered keys to 0 and schedules the due row, starting at 1 s and doubling to 30 s.

World Shards report presence the same way. `game_character_fact_report` holds the latest facts per
guid, and a newer computation replaces an unsent row. The row holds the facts rather than a
reference, because a Transfer's source no longer holds the Character when its departure report
goes out. The five-second Member Stats refresh then costs one batched report per World Shard, not
two rows per grouped player.

Revision fences stay as they are. The receivers keep their comparisons: equal Group revisions are
accepted (`realm_party.rs:832-837`), and older-or-equal Character, guild and profile revisions are
refused (`:371-379`, `realm_guild.rs:223-247`, `directory.rs:526-531`). Each report has a newer
revision than the last one sent to that World Shard. The fences then guard only Transfer and
Realm-restart reordering, not resent snapshots.

World-to-Realm profile changes stay edge messages on the call lane, because deletion tombstones and
the name-report completeness marker (`directory.rs:320-361`) live in the message.

Amended in step 3, part 1 (the report lane and the Realm's reports to World Shards):

- An IDC message is an HTTP POST to `/v1/database/{db}/call-from-database/{reducer}` on the sending
  host's own port (`idc_actor.rs`). In 2.14.0 that route keeps axum's default 2 MiB body limit:
  `standalone/src/subcommands/start.rs` at `7c3ee551` disables the limit only for publish, put,
  pre-publish and reset. A larger message gets 413, which `IdcResponse::from_http_parts` reads as a
  delivery error, so the host resends it forever without calling `on_result` and its stream never
  moves again. A report therefore holds at most 256 keys and 256 Group events and is halved until it
  fits in 1 MiB. The IDC HTTP client times out after 5 s and resends the same sequence, which the
  receiver deduplicates. A reducer's budget is about 60 s (`FunctionBudget::DEFAULT_BUDGET`).
- The Realm reaps `game_group_event` after 1 s (`EVENT_TTL_MICROS`), not 15 s, so a rebuilt report
  cannot read its events there. `game_peer_report_group_event` keeps each Group event that a change
  reported until every waiting World Shard accepted it or it expired: 15 s, or 120 s for a Package
  invitation, which World Shards apply after any delay. LIST and DESTROYED events, which no World
  Shard applies, are not kept.
- A due row exists only while its Peer Shard has keys or events to receive or a report in flight;
  an idle Peer Shard has none. A new due row starts after the newest stored Group event, which every
  earlier due row of that Peer Shard had accepted before it was deleted. The SpacetimeDB scheduler
  deletes a one-shot row whose reducer leaves it unchanged (`scheduler.rs`, row hash), so every
  path of `send_peer_report` rewrites or deletes it.
- Guild memberships are their own keys, marked by `member_changed`, instead of riding every guild
  snapshot. A report's guild entry carries the guild and its ranks only; the old snapshot's member
  list was never read by the receiver.
- The Package guild invitation is a sixth key kind, `PackageGuildInvitation`, reported to the
  Character's World Shard. Invitations queued as Peer Calls before this keep their resend rule.
- A deleted Character's profile tombstone also drops its Group copy on the World Shard, because the
  Realm Shard deletes its own copy and a report carries no row for it.
- A guild whose id or name belongs to a World Shard's guild from before its Shard role is skipped,
  not refused, and so is a membership in or out of such a guild. Before, a name clash made the
  insert panic.
- Group events go first: a report carries keys only with every pending event, so a report of one
  key carries all pending events, and the event fence below drops only state from outside the lane.
- Keys go into reports oldest first, not by kind, so Group keys that the five-second Member Stats
  presence marks again cannot starve guild, profile or invitation keys.
- Separate key and event caps. A failure halves the cap of what the failed report carried: its keys
  if any, otherwise its events. When a report of one key and pending events fails, the next report
  carries the events alone, and the key is blamed only if that report is accepted. Three blamed
  failures hold a key for 10 s, doubling up to 10 minutes; after the first hold one failure holds it
  again. An event that fails alone three times is dropped. A panic, an exhausted budget or a Refusal
  other than "caller is not a Peer Shard" blames; an outage blames nothing.
- Each stored Group event carries the revision of its change. A World Shard drops an event whose
  recipient's membership it held at a newer revision before the report arrived, as `main` did for
  a resent snapshot, and skips events at or before the newest one it applied from that Realm Shard.
- A World Shard receives every key when it gets a map or an Instance host, when the Realm Shard
  takes its role, and when it is listed again while it is a World Shard of the Realm. A scheduled
  replay marks 512 rows per call through two-column `replay_order` indexes, because 2.14.0 gives a
  primary key's unique index no range scan and merges a one-column index on it into that index.
- A report whose result reducer failed has no outbox row left; the due row's ten-minute check counts
  it as Undelivered.
- Character facts from World Shards, the Package guild presence request and the World-to-Realm
  profile call are part 2.

Amended in step 3, part 2a (Character facts from World Shards):

- `CharacterFacts` also carries `package: Option<PackagePartyAuthority>`. A Package Character's
  presence went as a Group command (`Action::Presence` on the party command lane) and a guild
  Request without an action (on the call lane); both need the authority the Realm Shard admits, and
  both would otherwise share step 2's call lane with player commands. They now go as facts, so a
  Package command queued under an older authority can arrive after facts that carry a newer one and
  be refused as "Package social authority changed"; before, the two shared one ordered lane.
- `report.rs` became direction-neutral first, as a mechanical change: the size cap and halving
  moved into it (`fit`), a built report names its kind, and the build goes to `realm_report` on a
  Realm Shard and to `fact_report` on a World Shard. Keys, caps, probes, holds and wakes are shared.
- A Character's presence and its guild facts are two keys and two rows,
  `game_character_fact_report` and `game_character_guild_fact_report`, of the same `CharacterFacts`
  type. A guild error then holds only the guild facts, and a departure, which carries presence
  alone, leaves waiting guild facts to go out with their own Character snapshot.
- The facts of a Character the calling World Shard does not hold are skipped and the report is
  accepted, because a departure that arrives after its Character moved is expected and must not
  hold the lane. Any other error refuses the report and the lane isolates that key.
- A key marked again while its report is in flight goes to the back of the lane, in both
  directions, so keys that change every round trip cannot keep the front.
- World-to-Realm profile changes are part 2b.

Amended in step 3, part 2b (World-to-Realm profile changes):

- A World Shard's profile changes and its full report with the completeness marker travel as Peer
  Call kind 6, `CharacterProfiles`, whose payload is the `ProfileReport` that the full report
  already used, decoded strictly. Kind 5 is part 2a's Character facts report. A refused or
  undelivered profile call resends until it lands, as today's retry did every second. An abandoned
  one settles; a World Shard keeps the deletions it reported in `game_unconfirmed_deletion` until
  the Realm Shard accepts them, and its next full report carries them again, because a deletion
  lives only in the message.
- The bare-list decode cannot go in this publish: rows that a World Shard or a Realm Shard on an
  older Module queued in `game_character_profiles` are bare lists, and decision 6 keeps their
  receiver until they drain. It goes with `idc_character_profiles` in publish B.

For part 2, found in part 1:

- Give the World-to-Realm fact reports the same first-mark order, events-first rule, failure caps,
  holds and size cap, and give their edges a revision as Group events have.
- `CharacterProfile`, `PartyCharacter` and `ReportedGroupEvent` are table rows and also part of kind
  4's layout, and `CharacterProfile` and `NameReport` are part of kind 6's. A column added to any of
  them needs a new kind number.
- Carry blame and holds to the fact reports only as part 1 ended with them: a parked due row wakes
  on a new mark, only a report of one key blames a key, and a lone event's failure count belongs to
  that event.
- A steady stream of Group events that a World Shard cannot apply still costs three failed reports
  per event before each is dropped. Consider blaming events by recipient, so that one recipient's
  bad events stop starving the rest.

### 8. One Transfer saga

Transfer and Package relocation move a Character by the same three legs. Import goes to the target,
and an accepted Import confirms the source's Transfer fence. Moved goes to the Realm, which applies
`plan_move`. Release goes to the target. Today the two copies hold about 950 lines without their
debug fixtures (`transfer.rs:72-858`, `package_relocation.rs:302-616`; lines at `2374d2b8f`).

Proposed: one `Transfer` call kind with `Import`, `Moved` and `Release` messages and a Traveller.
`Traveller::WorldSession` carries the connection, seeds, proof, Session, teleport counter, origin
and the `connected` flag of the second release. `Traveller::Package` carries the Package Account and
arrival row. Each step's Traveller-specific work is one match arm: Handoff adoption or sessionless
body restore, disconnect or `Relocation::Refused`. The Moved retry wait keeps Transfer's 30 s for
both Travellers.

This is the riskiest step, so it comes last. Rejecting it leaves Transfer in its own tables and
Package relocation on the call lane. Nothing earlier depends on it.

Amended for step 4, accepted 2026-12-02: kind 13 `Transfer` carries `Import`, `Moved` and `Release`
with a `Crossing` (`account_id` a plain field) and a `Traveller`; a World Session Import that is
Undelivered aborts, a Package Import resends; Moved resends with the channel's backoff. It ships in
four pull requests: 4.1 hardening without a protocol change, 4.2 Package relocation on kind 13, 4.3
the World Session on kind 13, and 4.4 publish B with step 2's.

Found in 4.1, on the pinned Host (`7c3ee551`), with two World Shards and a Realm Shard on one node:

- A host stopped after the target committed an Import, while the source could not yet record the
  answer (a reducer held its write lock), resent the Import after restart. The target answered from
  its stored outcome without importing again, and the source's result reducer then ran with `Ok` 6.8
  s after the kill. A host stopped while the source's result reducer ran resumed the same way. Both
  ended with one copy of the Character, on the target.
- A target whose Import trapped after writing its rows, or ran out of its budget (about 11 to 16 s of
  wall time), rolled back; the source aborted and kept the only copy.
- A source does not resend while its first request waits: a 12 s receiver drew no transport error
  (`retry_count` 0), so no duplicate delivery of one sequence was provoked.
- The source saves the answer before its result reducer and reuses it after a restart
  (`idc_actor.rs`, `run_idc_loop`); a failed result reducer still deletes its call.
- 2.14 makes an `on_result` reducer private, so only the database's owner can call it besides the
  host, which calls it as `Identity::ZERO` (`idc_actor.rs`, `callback_params`). The Transfer and
  Peer Call result reducers now refuse any other caller, so the Operator cannot forge a result; the
  other result reducers are left to their steps.
- One `game_peer_call` lane, measured with Package relocations, whose Import and Release already
  share it: an Import of 150 KB, 400 KB and 975 KB committed on its target 7, 8 and 32 ms after it was
  queued, and its relocation arrived after 39, 45 and 89 ms. Forty Imports of 400 KB queued at once
  took about 30 ms each; a small call behind them was answered after 1.37 s, the first relocation
  arrived after 1.39 s and the last after 2.02 s. With Imports on a lane of their own, the first would
  arrive about 0.23 s and the last about 1.4 s after the batch, from the same numbers. Accepted: one
  lane carries Imports and Releases. A Realm whose Shards run on different hosts must measure again
  before it relies on these numbers.
- A Transfer stuck behind its source fence is settled by asking its target (Peer Call kind 14,
  `operator_resolve_transfer`); see [a stuck Transfer](../character-transfer.md#a-stuck-transfer).
  The source keeps a departure record with the fence, and for a Package the crossing its Import
  carried, because the target compares every field of the Release with the crossing it stored.

Step 4.2 moves the Package Traveller to kind 13, `Transfer` (`native/transfer_call.rs`):

- Its message carries a `Crossing`, which names no Package, and a `Traveller::Package`. Package
  relocation converts it to and from the crossing its target stores in `game_package_arrival` and
  its source in `game_transfer_departure`, so `operator_resolve_transfer` works unchanged, and a
  crossing begun on kind 3 finishes on kind 13.
- The Import decodes its Account and its export blob strictly, after the sender, source and refusal
  checks; the message, the Account and the blob's envelope are pinned. A column added to the Account
  or to a table the blob carries makes an older target refuse the Import, and the Character turns
  back; [Manifest discipline](../character-transfer.md#manifest-discipline) says what an Operator
  does. A changed field of the message or the envelope takes a new kind number; a Traveller
  appended in step 4.3 does not, because an older receiver answers Undelivered.
- Upgrade, decision 6. Publish A sends every Package relocation step as kind 13 and keeps kind 3's
  receiver and result arm, the old `idc_package_relocation` receiver and its outbox and retry table,
  so rows queued before it still settle. A Shard on the earlier release answers kind 13 as
  Undelivered: a Package Import, Moved or Release resends until it runs. Publish B, batched with
  step 2's, removes kind 3's arms once every Shard runs publish A and then returns 0 for
  `SELECT COUNT(*) AS n FROM game_peer_call WHERE kind = 3` and no row of `game_peer_call_retry`
  holds a kind 3 call (`SELECT call FROM game_peer_call_retry`); `game_package_relocation_delivery` and
  `game_package_relocation_retry` go with step 1's publish B.

Step 4.3 moves the World Session Traveller to kind 13:

- `Traveller::WorldSession` carries the connection and the `connected` flag on every step; only the
  Import adds what the target needs to adopt the World Session (seeds, proof, the Session, teleport
  counter and `world_port`), because Moved and Release read only the connection and a crossing
  resolved "held" has only its departure record to build them from. The origin stays in the
  source's departure record, which an abort reads. The variant is
  appended, so a Package step keeps its layout. The Import decodes the Account, the Session and the
  export blob strictly, and each is pinned.
- A World Session Import that comes back Refused, Undelivered or Abandoned aborts: the source lifts
  its fence, restores the origin and closes the World Session, and the call never reaches the retry
  table. Moved and Release resend with the channel's backoff and cannot be abandoned.
- The saga hands the World Session to its Handoff at the Release. The Import writes the Handoff on
  the target, fenced by the arrival and with no deadline. The connected Release lifts the fence and
  starts the 30 s adoption deadline (`handoff::await_adoption`), so a Release that waited on resends
  never expires a Handoff. Its answer makes the source write the Handoff marker, or, when the source
  lost the connection, send a Release with `connected = false`. That one usually lands milliseconds
  later, finds the unfenced Handoff, drops it and reports the World Session closed; landing after
  the Handoff expired, it finds neither Handoff nor arrival fence and answers Ok. A connected Release
  that runs again within the deadline finds the Handoff and restarts its 30 s. Only a Peer Shard
  can cause that: the source sends the connected Release once, when the Realm Shard accepts the
  move, and resends it only after an `Err`, which committed nothing; the host answers a repeated
  delivery from the stored outcome without running the reducer. No client can keep a Handoff alive.
- The size check measures the kind 13 Peer Call row before anything is queued; its envelope stays
  under 1 KiB of the 64 KiB departure margin.
- The lanes, measured once on one node with the pinned Host. Forty World Sessions of about 390 KB
  each, acknowledged at once: Imports committed on the target 0.10 to 0.49 s after the first
  acknowledgement, and the loading screens ended 0.49 to 0.75 s after it (median 0.60 s). One
  crossing alone took 23 to 31 ms from acknowledgement to adoption. With 200 small calls queued to
  the Realm Shard in the transaction before the acknowledgement it took 385 ms, about 1.8 ms per
  call ahead of the Moved on that lane. Behind one Package Import of about 900 KB queued to the
  target just before, it took 47 ms. At that rate a crossing waits about 2 s for each thousand
  calls ahead of it on the Realm Shard's lane. No loading-screen timeout of the 1.12 client is known
  here, so no backlog is named at which a crossing fails. After an outage of the Realm Shard the
  channel's backoff has grown to its 30 s ceiling, so a player can wait up to about 30 s more on
  the loading screen once the Realm Shard answers again.
- Upgrade, decision 6. Publish A sends every World Session step as kind 13. It keeps
  `idc_native_transfer`, `idc_native_transfer_moved`, `idc_native_transfer_release`, their result
  reducers and the two retry tables, so a Transfer queued before it settles; their next step and
  their resends go on kind 13, and nothing new is queued on the old tables. A World Session crossing
  toward a World Shard on the earlier release turns back and disconnects its player; a move or
  release toward a Shard on the earlier release resends until it runs. Publish the Realm Shard
  first, then the World Shards, with gameplay closed. Publish B, after every Shard runs publish A,
  removes the old receivers once every World Shard returns 0 for `SELECT COUNT(*) AS n FROM <table>`
  on `game_native_transfer`, `game_native_transfer_moved`, `game_native_transfer_release`,
  `game_native_transfer_moved_retry` and `game_native_transfer_release_retry`.

### 9. Character facts: one report, three tables

Accept: Group presence and guild presence become one `CharacterFacts` value,
`{ character: PartyCharacter, guild: Option<GuildFacts> }`, in the World's fact report. `report()`
already sends both together. A Transfer departure sends `guild: None`, which keeps today's rule that
a departure is no guild sign-off. The Realm checks ownership once, then stores the Group row and the
guild row.

Reject merging the three Realm tables. The Group row and the guild row apply different online rules
on purpose ([guilds across World Shards](../architecture.md#guilds-across-world-shards)). The
profile row also carries directory ownership, with its own owner fence.

### 10. No shared payment saga

Reject. Both features hold copper on the World, settle on the Realm's answer, and retry a refund
when the purse is full. The shared code is about 15 lines each (`credit_purse` and a retry).
Everything else differs:

- Keys: an auction is keyed by operation and indexed by Character; a guild transaction is keyed by
  Character.
- Answers: an auction answer carries a partial charge and packets; a guild answer carries a result.
- Requests: a guild Verify has no row, and Close and Reconcile resend on refusal.
- After settlement: an auction imports or returns a Listing; a guild transaction consumes or
  reconciles a charter.

`game_guild_transaction.operation` is a typed column, so even renumbering its variants is a schema
change. `game_auction_retry` keeps only `Settle` after step 2.

### 11. Deletions that need no design

| Deletion | Safe when |
| --- | --- |
| `game_character_directory_update` and `idc_character_directory` (`directory.rs:240-250,413-422`) | Always: nothing inserts a row, so the table is empty on every Shard |
| `game_selection_reply` and `idc_selection_reply` (`realm_shard.rs:1106-1116,1131-1144`), and its sentence in `docs/schema.md:283` | Always, for the same reason |
| The legacy profile decode, `directory.rs:461-468` | Not in step 0: it is the live decode for `send_changes` and `publish_profiles`, which still send a bare `Vec<CharacterProfile>`. Step 3 replaces those senders and the decode |
| The three older admission layouts, `instance_shard.rs:43-71` and the bare-snapshot party leg | No World Shard runs a Module older than `Admission` and `AdmissionParty`. With no split Realm, this always holds. Done in [#1463](https://github.com/LyraCoreProject/LyraCore/pull/1463): `instance_shard.rs:36-52` holds only `Admission` and `AdmissionParty` |
| The 12 `#[default]` attributes above | Deferred until the upgrade floor reaches `41de8ceb0` (2026-11-25). `auto_migrate.rs:921` reads a default only for an added column, so removing an attribute changes no stored layout. But a Shard on a Module older than `41de8ceb0` lacks some of these columns, and its publish to a Module without the attributes refuses with "Adding a column … requires a default value annotation". Remove them when no Realm, a contributor's local Realm included, can still run a Module older than `41de8ceb0` |
| `operator_import_guild`, `operator_report_guild_characters`, `operator_route_auctions`, `operator_report_guild_petitions`, `operator_route_mail`, `operator_adopt_instance_placement`, and their import paths: about 480 Rust lines, 762 lines with their checks and documents | The maintainer rules out splitting a populated Realm in place, so a future split gets its own reviewed migration, as [migrating to the Native Host](../migrating-to-native-host.md#multi-shard-realms) already requires. `operator_set_shard_role` refuses a World role to a Shard that holds guilds, guild petitions or Listings. `operator_adopt_instance_placement` also served adding the first Instance host to a running split Realm; the closed-gameplay procedure in [Instance lifecycle](../instance-lifecycle.md#add-instance-hosts) replaces it. The reducers' Native Host checks and the `package_deletion.py` guild fixture are rewritten in the same change. The `ListingImport` and `Operation::Import` variants stay, because removing `Operation::Import` renumbers a typed column |

Step 0 also regenerates the bindings with `scripts/idc-bindings.py`. Dropping the two dead outboxes
is a client-breaking publish ([decision 6](#6-upgrade-keep-drain-drop)).

## ADR 0008

| ADR 0008 reason | Now |
| --- | --- |
| A retry table stores its feature's typed outbox row, and each outbox binds one reducer | Answered for the kinds that move. The channel has one row type, so one retry table holds all of them. Still true for the tables that stay |
| Removing a table aborts publish | No longer true as stated. An empty table drops, but only in a client-breaking publish. An outbox can never be retired as a plain table (`auto_migrate.rs:808-816`), so retiring means keeping its receiver. This proposal drops |
| `module/build.rs` cannot see a macro-generated table and reducer pair | Still holds. The proposal uses no macro |
| The pairs differ on purpose | Still holds. Each difference becomes a match arm. Delivery retries move to the channel. Domain waits stay: the Mail reroute, auction settlement, guild transactions, World Session end and the delivery lane's reroute |
| Fences differ per feature | Still holds. [Decision 7](#7-level-triggered-peer-reports) keeps every comparison |

If this is accepted, ADR 0008's retry decision is superseded for the kinds that move, and its fence
decision stands.

## Counts

Counted from the code for the 21-file layer. "Removed" lines are measured declarations and
plumbing. "Added" lines are estimates. The generated line count assumes size tracks argument
columns: 102 today, 36 after step 4.

| After | Tables | Outboxes | `idc_` | `on_result` | Retry or resend schedules | Hand-written lines | Generated lines |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Today | 89 | 35 | 35 | 25 | 14 | 12,635 | 5,331 |
| Step 0 | 87 | 33 | 33 | 25 | 14 | about -100; about -480 more with the Operator reducers | about -300 |
| Step 1, after publish B | 83 | 31 | 31 | 23 | 12 | -124, +200: about +80 | regenerated |
| Step 2 | 70 | 18 | 18 | 13 | 12 | -135 outbox structs and about -130 receiver wrappers: about -250 | regenerated |
| Step 3 | 66 | 14 | 14 | 11 | 10 | -280, +150: about -130 | regenerated |
| Step 4 | 61 | 11 | 11 | 8 | 8 | about 800 saga lines become about 550: about -250 | about 1,900 |

Step 1 publish A adds 2 tables, 1 outbox, 1 `idc_` reducer, 1 `on_result` and 1 retry schedule.
Publish B then removes 6 tables, 3 outboxes, 3 `idc_` reducers, 3 `on_result` and 3 retry schedules.

The hand-written count barely moves: about 650 lines, or about 1,130 with the Operator reducers. The
case rests on 28 fewer tables, 24 fewer receivers, 17 fewer result reducers and 6 fewer retry
schedules. It also rests on bounded retry rows, one place to version a payload, and a refusal told
apart from an older peer.

## Steps

Each step is one independently mergeable pull request. The `.py` checks run through
`native-host/check.py`; the `.rs` tests are under `module/tests/`.

| Step | Decisions | Owns | Tests | Upgrade |
| --- | --- | --- | --- | --- |
| 0. Deletions | 11 | `native/directory.rs`, `native/realm_shard.rs`, `native/instance_shard.rs`, `native/handoff.rs`, `native/replacement.rs`, `native/transfer.rs`, `remote_bindings/`, `docs/schema.md`. With the Operator reducers: `native/realm_guild.rs`, `native/realm_auction.rs`, `native/realm_petition.rs`, `native/realm_mail.rs`, `native/instance_allocation.rs`, the matching `native-host/*.py` and `docs/architecture.md`, `docs/instance-lifecycle.md` | `peer_shards.rs`; `realm_shard`, `handoff`, `character-names`, `instance-shard` in `check.py`. `additive_upgrade.rs` cannot reach these tables: its baseline `859c7257` has none of them. With the Operator reducers: `realm_guild.py`, `realm_auction.py`, `realm_petition.py`, `instance_allocation.py`, `package_deletion.py` | One client-breaking publish with gameplay closed; the dead tables are empty everywhere |
| 1. Channel and Package kinds. Publish A done in [#1471](https://github.com/LyraCoreProject/LyraCore/pull/1471); publish B open | 1, 3, 4, 5 | New `native/peer_call.rs`; `native/package_creation.rs`, `native/package_guild.rs`, `native/package_relocation.rs`, `peer.rs`, `docs/character-transfer.md` | `peer_shards.rs`: its retry tests move from the three Package retry tables to `game_peer_call_retry`; `package_creation.py`, `package_guilds.py`, `package_relocation.py`, `package_transfer.py` | Decision 6. `docs/package-api.md` stays true: a refused result still retries while its target is a Peer Shard |
| 2. Requests and answers, one pull request per kind: 2.1 Mail, 2.2 Communication, 2.3 Instance, 2.4 Auction, 2.5 Guild, 2.6 Party | 2, 5 | `native/realm_party.rs`, `native/realm_guild.rs`, `native/realm_petition.rs`, `native/realm_communication.rs`, `native/realm_auction.rs`, `native/instance_shard.rs`, `native/instance_reset.rs`, `native/realm_mail.rs`; each adds its kind to `native/peer_call.rs` | `petition_reconcile.rs`, `dungeon_run_binding.rs`, `peer_mail.rs`, `peer_communication.rs`, `peer_instance.rs`, `peer_auction.rs`; the `check.py` checks `realm-communication` (which runs `realm_guild.py`, `realm_petition.py`, `realm_mail.py`, `realm_auction.py` and `realm_meeting_stone.py`), `instance-shard`, `instance-allocation`, `package-groups` and `package-deletion`. The shared `instance-resets` check runs on one Shard and reaches no outbox | Decision 6, per kind |
| 3. Peer Reports. Part 1, the report lane and the Realm's reports, publish A open; part 2, Character facts, open | 3, 7, 9 | `native/realm_party.rs`, `native/realm_guild.rs`, `native/directory.rs`, `native/member_stats.rs`, `native/package_guild.rs`, `native/peer_call.rs` | `character_names.py`, which reads `game_peer_call_retry`; `instance_shard.py` and `realm_meeting_stone.py`, which read `game_party_projection_retry`; `realm_guild.py`, `package_groups.py`; a new durable test showing that a refused World Shard holds one due row and that a later change sends one report | Decision 6 |
| 4. One Transfer saga. 4.1, hardening, done in [#1505](https://github.com/LyraCoreProject/LyraCore/pull/1505); 4.2, the Package Traveller on kind 13, and 4.3, the World Session Traveller on kind 13, open | 8 | `native/transfer.rs`, `native/package_relocation.rs`, `native/handoff.rs`, `peer.rs`, `docs/character-transfer.md`; 4.1 adds `native/transfer_resolve.rs` | `peer_shards.rs` removal tests; `transfer_resolve.rs`; `package_transfer.py`, `package_relocation.py`, `transfer_recovery.py`, the Transfer and teleport checks in `check.py` | Decision 6. Publish A keeps the old receivers, so a Transfer in flight finishes; publish B needs the old Transfer outboxes and retry tables empty, not the source and arrival fences |

### Notes for later steps

Found in step 1; not done there.

- Nested Account bytes decode non-strictly inside the Gate (`realm_shard.rs:72-73`). A newer
  Module's Account sent to an older one drops its new columns silently, and an older Module's
  Account sent to a newer one fails the decode, which is a permanent Refused. Decision 5 meant to
  remove that for an older peer. Give the Account its own layout rule before Accounts change.
- Guild presence requests (one per `details_changed`) must become Peer Reports before step 2 puts
  player commands on the call lane, or they delay those commands. Done in step 3, part 2a.
- A refused Package guild invitation keeps its own retry row, which resends every 30 s with no end,
  until step 3 makes it a Peer Report.

Found in step 4.1; not done there.

- A Transfer whose target is lost for good stays stuck: the source fence and departure keep the
  Character unplayable, `operator_resolve_transfer`'s question never runs, and
  `operator_remove_peer_shard` refuses that target for its departure. Consider an explicit Operator
  reducer that declares a Peer Shard gone for good: it turns back every departure toward that Shard
  and bars its identity from ever being listed or heard again here, so a copy it might still hold
  behind an arrival fence can never be released into the Realm. It needs its own design and review.
- `begin_transfer` and its companions (`import_character_blob`, `confirm_import`,
  `finish_transfer`, `release_transfer`) are Operator reducers with no production caller; durable
  tests drive the ledger with them. A cross-Shard fence they make has no departure, so resolve
  refuses it. Consider moving them behind `debug_reducers`.
- The other result reducers outside the Transfer and the Peer Call channel do not check that the
  host calls them; their steps own them.

## What this does not change

- Client-visible behaviour. Every refusal still replays its `native_reply:` packets, Group events
  still expire after 15 s, and Member Stats still refresh every 5 s.
- Single-Shard behaviour. A Shard without a role writes no channel or report row, as today.
- The Package API. `package::request_relocation`, `take_relocation_result` and the Package Group
  and guild functions keep their signatures, and `docs/package-api.md` needs no edit.
- [ADR 0008](./0008-per-feature-cross-shard-retries.md)'s revision fences.

## Not determined

- Whether the Native Host's World Sessions survive a client-breaking publish. They survive only if
  the Host's connections are not among the clients that the drop disconnects. The durable drop test
  under way should answer this.
- Whether `spacetime publish --yes`, as `./lyracore` runs it, acknowledges a client-breaking plan.
- Whether two outbox tables may name the same remote reducer.
- Round-trip time of one Peer Call between hosts. Measured in step 2 on one standalone Host with a
  Realm Shard and one World Shard: about 610 calls/s with 100 B or 2 KB payloads (round trip
  1.6 ms mean, 3.2 ms p99), 456 calls/s with 64 KiB (2.2 ms). Calls queued at once arrive one round
  trip apart, so a lane sends one at a time. A call Undelivered once does not stall the lane: the
  calls behind it land at once, and it lands on its resend 1 s later, behind them. A delivery lost
  in transport was not measured; the host then resends it with a backoff from 100 ms to 30 s and
  blocks the lane.

  Estimated peak demand on one World Shard's lane to the Realm Shard once step 2 is done, for a
  Realm of N World Shards of P players each. Every request of step 2 rides this lane: Mail (kind
  12), Who and whisper requests and answers (9), Instance entries and their answers (11), auction
  requests (10), guild commands (8), and Group requests, Realm chat and Meeting Stone requests (7).
  Per player per second, without Package traffic:
  - Party, raid and guild chat lines 0.02, Group commands 0.005, whispers 0.01, Who queries 0.002,
    auction requests and pages 0.0033, guild commands and Mail 0.003, Meeting Stone, reset and
    Instance entry requests under 0.001. The Shard's own players' requests: 0.0433 × P, so about 22
    calls/s at 500 players and 86.6 at 2,000.
  - `/who` answers: each `/who` in the whole Realm asks every World Shard, so each lane carries
    0.002 × N × P answers, and the lane back the same number of queries. That grows with the Realm's
    population, not the Shard's: 16 a second at N = 4, P = 2,000.
  - Whisper answers: since step 2.2 a whisper to a Character the Realm Shard knows asks only that
    Character's World Shard, which answers on its own lane, so each lane carries 0.01 × N × P / N =
    0.01 × P answers: 20 a second at P = 2,000. A whisper that asked every World Shard would make
    this 0.01 × N × P, 80 a second at N = 4.
  - Auction pages are part of the auction term, and a client sets their rate. A World Session has
    one list request in flight (step 2.4), so a session that browses as fast as it can holds one
    call in each direction at a time and waits a round trip of both lanes between pages: that
    bounds what one session takes of the lane to its turn in the queue, not to a rate, and a
    per-session rate limit stays a follow-up. A request carries the Character's learned spells,
    4 bytes each, only for the usable-items filter, so most requests are about 100 bytes; the
    measured rate is the same at 100 B and 2 KB.
  - Chat: a line holds at most 255 characters, at most 1,020 bytes of UTF-8, beside the speaker's
    facts (about 0.3 to 1 KB with auras and pet), so a chat call is under 2.1 KB, 0.2% of the
    1 MiB Message Ceiling. The World Shard's flood limit runs before the send.
  - Together: P × (0.0533 + 0.002 × N) calls/s per lane. N = 4, P = 2,000: 86.6 + 16 + 20 ≈ 123
    calls/s, about 369 with a threefold burst, against the measured 610.

  Character profiles (kind 6) and Transfer resolution (kind 14) add under 0.0001 calls per player
  a second: a profile changes on creation, rename, deletion and the first report after a publish,
  and a resolution runs only for a stuck Transfer.

  One lane sends one call per round trip, so it carries a burst of B calls a second while a round
  trip stays under 1 / B: about 2.7 ms for the 369 above. With the measured 1.64 ms round trip on
  one host (610 calls/s), the command lane is enough while 3 × P × (0.0533 + 0.002 × N) ≤ 610: P
  up to about 3,300 at N = 4, 2,900 at N = 8, 2,400 at N = 16 and 1,700 at N = 32. On separate
  hosts a round trip of 2.5 ms (400 calls/s) brings N = 4 down to about 2,200.

  The lane that binds first is the other direction: the Realm Shard's delivery lane to each World
  Shard (`game_world_delivery`, one outbox row in flight per World Shard). `relay_chat` writes one
  row per recipient of a Realm chat line, so a World Shard's delivery lane carries one row for each
  line each of its P Characters hears, whatever N is: 0.02 × A × P rows a second for an audience of
  A. If all chat were party chat (A = 5) that is 0.1 × P, 200 a second at P = 2,000 and 600 in a
  threefold burst, at the measured 610. Raid chat (A = 40) is 0.8 × P, and guild chat with 100
  members online is 2 × P. With 0.01 party, 0.005 raid and 0.005 guild lines (100 online) per
  player, the lane carries 0.75 × P rows, 2.25 × P in a burst: it is full at about 270 players per
  World Shard, an order of magnitude before the command lane. Whisper replies, guild replies and
  auction notices ride the same lane at under 0.02 × P; Group events travel in Peer Reports.

  The relief that follows from these numbers is one delivery per chat line per World Shard that
  holds a recipient, carrying the line once and its recipients, which that World Shard fans out to
  its World Sessions. It is built: Realm chat lines and the guild events every member gets alike go
  as one `game_world_fan_out` row per World Shard. Measured with the durable bench
  `realm_fan_out.rs`, rows the Realm Shard queues for one guild line, before and after:

  | Recipients | 1 World Shard | 2 World Shards | 4 World Shards |
  | --- | --- | --- | --- |
  | 11 | 11 → 1 | 11 → 2 | 11 → 4 |
  | 101 | 101 → 1 | 101 → 2 | 101 → 4 |
  | 501 | 501 → 1 | 501 → 2 | 501 → 4 |

  That table shows the row count, not the lane's throughput: the host waits for the World Shard's
  reducer before it sends the next row, so a Fan-out's sends add to its round trip. A World Shard
  sends one line to 500 World Sessions in about 4.4 ms of one reducer
  (`a_world_shard_sends_one_line_to_500_world_sessions_in_one_short_reducer`), far under the 250 ms
  at which one call holds a Shard too long, and a Fan-out carries at most 1,000 recipients, about
  32 KB. Measured end to end on one host (`the_delivery_lane_carries_guild_lines_with_a_fan_out_of_25_and_500`),
  one World Shard's delivery lane carries about 450 Fan-outs a second of 26 recipients each
  (2.2 ms a row) and 113 a second of 501 (8.8 ms a row), so a row costs about 1.8 ms plus 14 µs a
  recipient. With the mix above, a World Shard's rows reach few recipients each (party and raid
  lines mostly one World Shard, guild lines spread over N), about 450 a second, and it carries
  P × (0.015 + 0.005 × N) of them, 3 × P × 0.035 in a threefold burst at N = 4: it fills at about
  4,300 players per World Shard instead of 270. At worst, when every audience spans every World
  Shard, it carries 3 × 0.02 × N × P in a burst: about 1,900 players at N = 4 and 940 at N = 8.
  With the mix above the command lane now binds first (3,300 at N = 4); its `/who` term is the only
  one that grows with N and is ordered with nothing, so it would be the first to move to a lane of its own.

  A crossing Character adds hand-back traffic. A Realm chat line that reaches a source World Shard
  while a recipient's Transfer is pending, or after a Transfer released the recipient's connection
  there in the last 15 s, goes back to the Realm Shard as one kind 9 call on that Shard's command
  lane; a connection that simply ended hands nothing back, so a Native Host that drops a World
  Shard's 2,000 connections adds no calls. The Realm Shard keeps the line until the recipient
  arrives elsewhere and then sends it once, as a one-recipient Fan-out on the target's delivery
  lane, which the target parks until adoption. For C Characters crossing for W seconds while they
  hear r lines a second, that is C × r × W calls and as many rows, and no resend. In the boat case,
  40 Characters of a raid crossing at once for up to about 2 s, the mix's raid rate in a threefold
  burst (0.6 lines a second) makes 48 calls and 48 rows; a raid chatting 5 lines a second makes 400
  of each, about 0.65 s of the source's command lane (610 calls a second) and about a second of the
  target's delivery lane. A kept line is looked at again once a second until its recipient arrives,
  at most 2 reducers each in the boat case.

  To name a line it sent, the Realm Shard keeps each answered Fan-out a recipient in transit may
  need until the line expires, 15 s after it was spoken. A row carries the packets and 32 bytes a
  recipient, about 0.9 KB with the mix above; at P = 2,000 and N = 4 a World Shard's rows come to
  about 1,050 (0.9 MB), and the Realm Shard holds every World Shard's, about 3.7 MB, three times
  that in a burst. The Realm Shard keeps about 8 MB of answered rows per World Shard
  (`game_realm_fan_out_lane.kept`, which counts packets and recipients but not each row's own
  fields); past that an answered row goes at once, and a recipient in transit misses that line.
  The 1,000 Fan-outs `queued` counts, at most about 32 KB each, and the kept rows come to about
  40 MB per World Shard, but that is not a bound: `queued` does not count a refused Fan-out waiting
  250 ms to go again, so a World Shard that refuses every Fan-out leaves the Realm Shard holding
  every line sent to it in the last 15 s. One reaper deletes expired rows
  once a second while any exist, instead of one scheduled reducer per row, which would be about 280
  a second at P = 2,000 and N = 4.

  A Realm with Shards on different hosts must measure its round trip before it relies on one lane of
  either kind. Step 4.1 measured large calls (Transfer Imports of up to 975 KB) on one node; see
  [decision 8](#8-one-transfer-saga).
- Whether dropping an outbox table removes its `st_outbound_stream` rows.
- Row counts of the old tables on the production Shard. This proposal read no production state.
- The pinned Host revision. `native-host/prepare-host.py` pins `7c3ee551`. The local Host checkout
  is at `08e1aba` with local changes and has no IDC actor, so delivery semantics above come from the
  Module's 2.14.0 crates only. Step 3 read the IDC route and its body limit from `client-api` and
  `standalone` at `7c3ee551`.
