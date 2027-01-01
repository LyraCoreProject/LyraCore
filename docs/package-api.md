# Package API, version 5

The Package API is the part of the Module a Package may name. A Package compiles into the Module
and can reach any `crate::` path the compiler resolves. This document says which of those paths
core will keep working. `cargo test -p lyracore-source-scan --test package_api_lint` reports paths
outside that contract.

See [Packages](../packages/README.md) for installation instructions and
[the Reference Packages](https://github.com/LyraCoreProject/packages#packages) for working examples.

A Package with Rust needs a Source Checkout. A Release cannot compile Rust, so it refuses the Package.
To include the Package in a [Custom Release](./releasing.md#build-one), add it to a Source Checkout.
For a checkout of 0.2.0, run `lyracore build --version 0.2.0+myname`.

## Version 5 changes

LyraCore 0.1 and 0.2 use version 5 for the vmangos World Source. The Official Release installs the
collection commit recorded in `release.json`. A Source Checkout selects the `api-v5` tag from this
page's heading. Packages CI moves that tag to each `main` commit that passes the compatibility
checks.

Version 5 is still a draft in 0.2. A breaking change lands in LyraCore first, then in the collection.
Until the collection change is on `main` and CI moves the tag, `lyracore packages add` in a
Source Checkout can install a collection that fails to compile against Core.

### Owner Identity retired

Version 5 retires the `owner_identity` column (see [schema conventions](schema.md#1-conventions)):

- `character_owned!` has no `restamp` form.
- `package::character::build_player_entity` and `package::fixture::learn_spell` no longer take an
  owner Identity.
- A Package row literal writes `tables::RETIRED_OWNER_IDENTITY` to an `owner_identity` field.
- Package code reads no `owner_identity` field.

### Spawn identifiers from vmangos

Imported creature and GameObject spawn identifiers now come from vmangos. A Package Delta that names a
classic-db `spawn_id` must be rebuilt against the vmangos import.

The same number can identify a different placement. It is not safe to reuse a Spatial Claim because
its numeric key still exists. Recheck the entry, map and position, then rebuild the Delta and its
evidence against the new Import Revision.

Package and Operator identifier ranges keep their values.

### Unit positions

Version 5 adds `actor::position` (see [Action observations](#action-observations)). The stored position
of a creature on a leg changes only when the leg crosses a cell or a Character's sight boundary, lands,
halts or is replaced ([ADR 0012](adr/0012-narrow-unit-rows.md) §4). A Package that asks where a unit is
therefore reads `actor::position` instead of `WorldEntity`'s `x`, `y`, `z` and `orientation`.

### Dropped `game_world_entity` indexes

Version 5 drops the `game_world_entity` indexes `by_map`, `by_grid`, `by_cell_entry` and
`by_regeneration_type` (ADR 0012 §1). A Package reads:

- a partition with `by_cell().filter((map_id, instance_id))`;
- a cell with `by_cell().filter((map_id, instance_id, cell))`.

It filters by `entry` in memory. A search by cell does not find a
[sleeping patrol](#sleeping-patrols).

### Sessionless bodies at a Shard Start

Version 5 takes every sessionless body out of the world at a Shard Start
([ADR 0013](adr/0013-volatile-tables.md#the-departure-at-a-restart)). A Package that has bodies there
restores each one with `actor::restore_sessionless_body`, from the new hook `on_shard_start` or later.

## Compatibility promise

**May be relied on.** Everything listed below keeps working across core changes at this version:

- A hook event keeps its name and its payload fields.
- A listed operation keeps its name, its parameter order and its Refusal behaviour.
- A table accessor keeps its name.

**May move with notice.** The surface grows by addition: a new hook event, a new payload field, a new
operation. A change that breaks a Package bumps this version, except while version 5 is a draft. The
pull request that bumps the version says what broke. An `_Avoid_` rename or a module split may move a
path. The build then fails, and [the lint](#the-lint) names the new path where it knows it.

**Never promised.**

- Every `crate::` root not listed here.
- Row layouts of tables a Package does not own.
- The order core operations run in, beyond the ordering stated below.
- Anything reached through `ctx.db` that is not a listed table accessor. It compiles, and core may
  change it in any release.

The Package API is a compatibility contract, not a sandbox. Compiled Package code runs inside the
Module with full access to every table, exactly as `lyracore packages add`'s Trust Review states. The
lint tells a Package author when core moved under them. It stops nothing at run time.

## Spell effect kinds

Convert a row's `kind` byte with `crate::actor::EffectKind::try_from`. Core appends kinds without a
version bump, so a `match` on `EffectKind` needs a wildcard arm.

## The surface

### Marker macros

The sanctioned extension points are text-scanned markers that `module/build.rs` turns into registry
entries:

- `game_hook!`
- `game_tick_pass!`
- `game_client_command!`
- `character_owned!`
- `encounter_package!`
- `game_package_characters!`

Write each exactly as its `macro_rules!` in `module/src/lib.rs` shows.

A `game_tick_pass!` runs every 500 ms. In a World Shard that no Character has been in for 60 seconds, it
runs every 4 seconds until a Character enters. So measure time with the clock, and never count passes.
Creatures stand still in such a Shard: a pass can place or remove one, but its movement and combat AI
wait for a Character. A Character that the Package itself places also counts.
[A dozing Shard](./schema.md#a-dozing-shard) has the full rule.

A Package table that is keyed by `character_guid` needs a `delete` marker and a transport arm. Without
them, a deleted Character leaves rows behind, and a Transfer does not carry its rows.

### Hook catalogue

Handlers are notify-only: they observe the payload and may act through the operations below. There is
no veto and no fold. The `*Payload` structs in `module/src/hooks.rs` define the events and their fields.

#### `on_shard_start`

`on_shard_start` runs once at the end of every Shard Start, in its transaction and before any other
reducer.

- By then no Character is in the world, sessionless ones included.
- Each Character counts as having left at its last save.
- A Package drops the state of its own that referred to something in the world. It can rebuild its
  Characters' bodies there or in a later pass.
- A panic in a handler fails the start, and the Shard stays closed. While one Shard is closed, the game
  ports refuse every player. The Host does not try again: publish a corrected Module to open the Shard.
- Runtime Scripts cannot handle this event.

A publish ends with a Shard Start, so a Package that `packages apply` adds gets this event at once. A reload
of `lyracore dev watch` is no Shard Start. A Package added that way first gets this event at the next publish
or restart, so do first-time setup in a tick pass.

### Session-less action consent

`actor::set_sessionless_action_consent(ctx, character_guid, allowed)` records a core-owned consent
projection during bot setup or controller selection. Call it for repeated selection too. Each call
clears that Character's last completed Character Relocation. Do not call it on decision ticks. Absent
consent permits sessionless actions.

Core checks current consent before local invite, leave and automatic acceptance operations. The consent
Gate and group action run in one transaction. Suppressed consent leaves an incoming invitation
unanswered. `emit_bot_invite_intent` and `emit_bot_leave_intent` apply these operations directly. A
group invariant failure aborts the transaction because those Package operations return no outcome.

#### Realm requests and Group presence

On a World Shard, these verbs submit durable requests to the Realm for Characters on Package-owned
Accounts.
`accept_group_invite` returning success means the request was queued. Read the projected Group
membership to observe completion. The Realm owns the roster and applies faction, capacity and leader
Gates. A command the Realm refuses, or cannot run, is logged and dropped. No World Session is created.

Building or removing a live Package Character and changing its consent publish Group presence. Each
change advances a durable authority revision. The Realm refuses an older revision after it observes the
newer one. A request already admitted by the Realm is not undone by a later consent change.

Invitations to a Package Character return to its World for a fresh consent Gate before automatic
acceptance. A delayed automatic acceptance names the invitation and its inviter and cannot accept a
different one. `accept_group_invite` names neither: it accepts the invitation that is pending when it
reaches the Realm.

A Shard Start ends every pending Group and guild invitation, so a Package that keeps state about an
invitation drops it in `on_shard_start`.

#### Publishing and presence reports

Publish all Shards before using this path. After upgrading Worlds that already have live Package
Characters, call `operator_report_package_groups` on each World to publish their current presence.

Grouped Package Characters refresh their remote member statistics every five seconds while active.
Statistics travel as Character facts in Peer Reports and keep the existing consent revision. The World
stops its refresh timer when no active Package Group members remain.

### Sessionless guild membership

`actor::guild_invitation(ctx, guid)` reads a pending `GuildInvitation`, and
`actor::guild_membership(ctx, guid)` reads the current membership. A Package explicitly calls one of:

- `accept_guild_invite`
- `decline_guild_invite`
- `invite_to_guild(ctx, guid, target_guid)`
- `leave_guild`

These verbs require a Package-owned Account, a live body, current ownership and Sessionless Action
Consent. Guild invitations are not accepted automatically. Accept and decline name the exact invitation
observed on the World; a changed invitation is refused.

On a single-Shard Realm these verbs apply immediately. On a World Shard, `Ok(())` means the durable
request was queued. Read the invitation and membership projections to observe completion. Realm
Refusals are logged. The Realm applies the existing guild rank, faction, ignore and leader Gates. This
does not grant a Package guild creation or GM rights. No World Session is created.

#### Guild presence

- Guild presence shares the Group authority revision and consent fence.
- Body and consent changes publish presence. Level and zone changes refresh roster details without
  advancing that fence.
- Accepted, declined and disbanded invitations clear the World's projection. A retained revision keeps
  a delayed invitation from restoring a cleared one.
- A Shard Start ends every pending guild invitation. Other queued guild messages survive it.
- A pending invitation follows its Character: when guild presence first arrives from another World
  Shard, as after a Package relocation, the Realm Shard reports the invitation to that Shard.

Publish all Shards before using the guild verbs, then call `operator_report_package_groups` on each
World that already has live Package Characters. The report now publishes both Group and guild presence
and restores pending guild invitations. Existing table layouts are unchanged.

### Package-owned Accounts

`package::create_character(ctx, package_name, name, race, class) -> Result<u64, String>` creates a
Character with no Session and returns its guid. It refuses with:

| Refusal | Cause |
|---|---|
| `NAME_IN_USE` | The name is taken. |
| `INVALID_RACE_CLASS` | The imported CharBaseInfo does not list the race and class pair. |
| `CHAR_CREATE_DISABLED` | The faction is disabled. |
| `CHAR_CREATE_PVP_TEAMS_VIOLATION` | The Character would be a second faction on one Account of a PvP Realm. |

It also returns the guid range Refusal. These Refusals write nothing. The operation does not apply the name policy for client-created
Characters, so check the name yourself. Synchronous Package creation requires a single-Shard Realm. A
World Shard refuses it because creation must reserve a name on the Realm Shard first.

The Character goes on the first Account that `package_name` owns with room for another Character. When
every owned Account is full, Core creates a new Account without credentials, so no login can reach it.
`game_package_account` records `package_name` as its owner. That record is a Core table, so it stays
when the Package is disabled. Pass the Package's own name.

The Character starts at the Realm's starting level (1 by default) at its race and class start position,
with zero gender and appearance bytes. The Package places it, levels it and builds its live entity.

### Package Character deletion

`package::delete_character(ctx, package_name, guid) -> Result<(), String>` removes a Character on an
Account owned by that Package. Call it on the Character's current World, or on a single-Shard Realm.

It refuses when there is any of:

- a World Session or Account Claim;
- a Transfer Escrow or Intent;
- a pending Package relocation;
- a pending guild or Auction transaction;
- retained Auction value;
- a Character that is Guild Leader.

It accepts live and Dormant Characters. Deletion of a live body runs logout cleanup and hooks first.
Propagate any error to abort the calling reducer, so that hooks and deletion commit together.
Sessionless Action Consent does not prevent retiring a Character. The Package Account remains.

Success means local deletion and the durable Realm notification committed. Realm name release,
directory removal, Group and guild cleanup, and profile deletion settle asynchronously and survive Host
restart. A new creation can reuse the name after that cleanup settles. This uses the existing Character
deletion protocol and creates no World Session.

`package::character::cascade_delete_character` remains a low-level compatibility operation. It does not
notify the Realm and is also used for source cleanup during Transfer. Packages must use
`package::delete_character` for actual deletion across Shards.

### Asynchronous Package Character creation

#### Request

`package::request_character(ctx, package_name, name, race, class) -> Result<u64, String>` returns a
durable request id. Call it on the World Shard that owns the race/class start map. Retain that id in
Package state; do not submit the same creation again on each tick.

The Realm reserves the name and selects a Package-owned Account. It counts pending creations toward the
Realm's Character limit (ten by default) across all Worlds. The World creates the Character without a
Session. It uses the same starting state and creation Gates as synchronous creation. On a single-Shard
Realm, creation finishes in the requesting transaction.

#### Result

`package::take_character_result(ctx, package_name, request_id) -> Result<package::CharacterCreation, String>`
returns `Pending`, `Created(guid)` or `Refused(reason)`.

- `Pending` leaves the request intact.
- A completed result is consumed in the caller's transaction, so record the guid or refusal in Package
  state in that transaction.
- A missing request or a different Package name returns an error.
- A Package may retain at most 64 requests on a Shard, including unread results.

#### Delays, refusals and recovery

- A restart or delayed reply does not release the name or discard pending work.
- A confirmed creation Refusal releases the name.
- A refused result retries while its target is a Peer Shard.
- A refused Grant retries its Refusal to the World until the World accepts it.
- A refused Request settles as `Refused` at once.
- A Request or Grant that its target cannot run, for example while that Shard still runs an older
  Module, leaves the request `Pending` and resends until it runs. If it never can, the Operator
  [abandons it](character-transfer.md#abandoning-a-peer-call), and the request settles `Refused`.
- When the Operator removes the Realm from a World's Peer Shards after that World applied its Grant,
  the World settles the request as `Created`, because the Character exists there. The Realm then has no
  directory entry for the Character. Its guid-0 name reservation still counts toward the Realm's
  Character limit and refuses Realm Teardown. After the Operator adds the Peer Shard again, run
  `operator_report_character_profiles` on the World to complete the Realm's records.

The Package must wait for `Created` before placing or activating the Character. Creation does not move
Package tables, activate Group presence, or enable guild or cross-Shard relocation operations. A
`Created` result settled after the Realm was removed does not mean the Realm knows the Character. The
Realm refuses its guild and Group requests and its relocation `Moved` until that report.

#### Before use

Publish all Shards before using this interface and complete the
[Character-name import](architecture.md#upgrade-character-name-reservations). Package Accounts are
allocated on the Realm and copied with their ownership to the requesting World. Conflicting legacy
World Account ids or usernames refuse creation without overwriting that World state. Reconcile such
Accounts before retrying. This addition does not migrate existing Package Accounts.

### Asynchronous Package relocation

#### Request

`package::request_relocation(ctx, package_name, guid, trigger) -> Result<u64, String>` requests an
imported AreaTrigger crossing for a live Character on a Package-owned Account. Core checks the source
volume, Sessionless Action Consent, movement and Account ownership Gates. The imported route selects the
destination; Packages do not supply a Shard or landing position.

Propagate an error to abort the calling reducer. On success, retain the returned request id on the
source Shard and do not request the same move on each tick.

#### Result

`package::take_relocation_result(ctx, package_name, request_id) -> Result<package::Relocation, String>`
returns `Pending`, `Arrived(world)` or `Refused(reason)`.

- `Pending` retains the request.
- A terminal result is consumed in the caller's transaction.
- There is at most one Pending request per Character and at most 64 retained requests per Package per
  Shard.
- The result stays on the source even after its Character has moved. Keep the polling state outside the
  Character-owned Transfer manifest.

`Arrived` means the body is available on its destination. It does not promise that all asynchronous
social projections have arrived. No World Session or client Handoff is created.

#### Dungeon entry, Transfer and recovery

- Dungeon entry uses Realm Instance allocation and the Group snapshot. Core checks consent, authority
  and the entrance again when admission returns. A refused or expired admission leaves the Character on
  its source.
- Once Transfer freezes the Character, later consent changes do not cancel the move.
- Import refusal restores the source body.
- An import that its target cannot run, for example while that Shard still runs an older Module, leaves
  the request `Pending` and the Character frozen on its source, and resends until it runs. If it never
  can, the Operator [abandons it](character-transfer.md#abandoning-a-peer-call), which restores the
  source body and settles the request `Refused`.
- After import succeeds, directory and release failures retry with the target fenced.

Local crossings finish in the requesting transaction, except dungeon admission on a World Shard, which
still goes through the Realm. Cross-Shard movement carries the Character-owned Transfer manifest,
including Package tables with transport arms. Shard-owned Package state does not move.

These requests do not create the controller-generation receipt used by
`enter_sessionless_areatrigger`. See [Transfer ordering](character-transfer.md#package-relocation) for
recovery behavior.

#### Before use

Publish every Shard before using this API. Package Accounts must already have Realm ownership and
Character directory entries, as established by asynchronous Package creation. Reconcile legacy Account
conflicts before retrying a refused import. This API does not convert existing Packages to use
asynchronous relocation automatically.

### Package Teardown

`teardown_package(package_name)` is an Operator reducer. It empties a Package before the Package leaves the
build, because a publish removes a table only [while it is empty](danger-zones.md#removing-a-table).

`lyracore packages disable` calls it on every Shard of a Realm that has data, for a Package with Rust. Before
that it shows the rows that go, and asks. A Custom Release refuses to disable a Package that it has built in.
Then `lyracore packages apply` publishes rules without the Package. If a table of the Package got a row in
between, the publish refuses, names the table and changes nothing. In that case, enable the Package and
disable it again.

In one transaction, teardown does these steps:

- It makes each Character of the Package a Dormant Character. The Character goes offline and loses its
  live entity, its Sessionless Action Consent and any pending Transfer Intent. Its Account and Character
  rows stay.
- It empties every table the Package declares, except its outbox tables. The Host deletes a row of an
  outbox table when the message gets its answer, and a publish refuses while such a row is left.
- It deletes the Package's Package Config rows.
- It stops every hook, tick pass, encounter handler and client command the Package registered.

The Characters of a Package are the Characters on Accounts it owns, plus the guids its
`game_package_characters!` read returns. Register the read when Core cannot find every Character through
ownership, as with a Character on an Account made before Package-owned Accounts existed. A Character
with a World Session is never made Dormant.

Teardown refuses, and writes nothing, while either of these is true:

- One of these Characters has a Transfer escrow row or a claimed Transfer Intent, because the escrow
  names the Package's tables.
- A local Package creation or relocation request, or a Realm name reservation for the Package, is
  pending.

Successful teardown discards unread completed creation and relocation results.

A Package stays stopped until the first tick of a build that does not compile it. Enabling it again then
starts it fresh: empty tables, default Package Config, and no Characters from before. Its old Characters
stay Dormant.

### Encounter kernel

`crate::package::encounter` holds the encounter state machine and the choreography verbs a Package
drives it with. Core ships its own encounter scripts on the same state machine.

A handler that a Package registers with `encounter_package!` gets that binding's encounter notifications
instead of Core's script, so it must do all of that script's work. Core still records the encounter
state, and Core code that a map script or creature script calls directly still runs. Two Packages that
handle one binding fail with an error.

`EncounterSignal::Reset` requests the not-started state after an evade. It does not install a handler or
reset Package state on its own. Encounter handlers must handle added signals with a wildcard arm, as
with [effect kinds](#spell-effect-kinds).

`move_to_point` sends the creature on one leg from the point the client draws it at. The creature's
stored position stays at the leg's start until the leg crosses a cell or a Character's sight boundary,
and reaches the destination when the leg lands. A Package that needs the arrival therefore schedules it
from the leg, as a relay arrival does, and does not read the destination from the row at once.

### Actor verbs and helpers

`crate::actor` holds explicit-guid operations that apply the Gates of the core operation each names.
Player reducers, debug reducers and Package bots share them. Every Gate stays in the operation that owns
it, and the caller authorizes the Actor before entering. The named re-exports in `module/src/actor.rs`
are the supported operations.

Return types:

- Existing verbs keep `fn verb(ctx, actor_guid, ..) -> Result<(), String>`.
- A `request_*` verb returns a typed outcome instead: accepted work or a Refusal, and a Cast Handle for
  a pending cast.

To add a consumed verb, add it to the re-exports in `module/src/actor.rs`. If its operation is inlined
in a sender-bound reducer, extract the operation and let both callers use it. Delete unused verbs.
`package_only!` allows unused imports because Packages select what they need. `debug_only!` allows them
only in a build without `debug_reducers`.

#### Casting

`actor::request_cast(ctx, actor_guid, spell_id, target_guid)` returns
`Result<actor::CastStart, actor::CastRefusal>`.

| Result | Meaning |
|---|---|
| `Started` | Carries a Cast Handle. |
| `Waiting` | Carries an existing cast's original identity, spell, target, and current due time, even when the new request names a different spell or target. It never restarts that cast. |
| `Resolved` | Effects dispatched synchronously. This does not imply a projectile hit. |

Channeled spells return `UnsupportedChannel` until bot requests can retain their lifecycle. Client casts
keep their existing channel behavior. `actor::cast_at` is the adapter that discards this distinction.

Character Actor requests require the spell in `game_player_spell`, unless the Character knows its book
successor in `game_spell_book_successor`; that earlier rank answers `UnlearnedSpell`. Creature and
triggered spell-engine entries keep their existing spellbook exemption.

A scheduled cast ends through `on_cast_finished`. Its payload carries the caster, target, scheduled
identity, and `actor::CastFinish`. Packages must match the scheduled identity before updating retained
work. The hook runs after the pending row is removed. An instant cast returns its result directly and
does not fire this hook. `on_cast_resolved` keeps its effect-dispatch contract.

`actor::pending_cast` reads the current Cast Handle by caster. Refusal kinds are supplied by the owning
Gate. `Other` preserves a Gate's message when no current caller needs a separate policy.
`UnlearnedSpell` and `NoLineOfSight` identify the spellbook and targeted visibility Gates.

`actor::cancel_cast_attempt(ctx, caster_guid, scheduled_id)` cancels only that scheduled cast.
`actor::expire_cast_attempt(ctx, caster_guid, scheduled_id, deadline_micros)` also requires the caller's
action deadline to have passed. Both return whether they removed the cast and report `Cancelled` or
`Expired` through `on_cast_finished`. A stale identity cannot cancel a replacement.

#### Party facts

`actor::party_facts(ctx, character_guid)` reads the Character's durable party roster. An absent
membership returns `Ok(None)`. Party facts cover every Raid member, whatever the Subgroup.

- It names the leader and every member, with nullable live position, health, and death facts.
- Live Units supply their current map and Instance.
- An absent Unit can retain a certified partition from retained coordination records.
- Pending Transfer, unknown location and departed-member fences expose no partition.
- Enemy facts cover hostile creatures with current party melee, cast, threat, or control evidence.
  Hostile Characters are excluded because PvP party assistance is outside this contract.

A membership whose Group row is missing returns `MissingGroup`.

`FightLimit` reports any of:

- more members than the Group's kind holds (5 in a Party, 40 in a Raid);
- more than 24 incoming melee rows or more than 24 threat rows for one member;
- more than one pending cast for one member;
- more than 24 aggregate enemy GUIDs.

For each retained enemy, the read permits 80 threat sources, 64 Auras of any kind, and three effects on
a pending spell.

`MissingGroup` and `FightLimit` are the two failures here. Either one returns `PartyFactsUnavailable`,
so a Package can hold party control instead of acting from an arbitrary prefix.

### Action observations

#### Attack and quest requests

`actor::request_attack` returns `AttackStart::Armed` or `AlreadyArmed`. `AlreadyArmed` keeps the current
melee swing timer. After either result, an in-range Character turns toward the exact admitted target
when Core's facing Gate would block its swing, unless an active movement leg still owns its position and
facing. Both results mean an engagement was accepted; neither proves a hit. `actor::attack` and client
operations use the same rule: an attack on the current melee target changes nothing.

`actor::request_accept_quest` and `request_turn_in_quest` complete synchronously. They return
`Result<(), ActionRefusal>`, with the same core Gates and effects as the client operations. They have no
waiting, cancellation, or expiry phase.

Attack requests also return `ActionRefusal`. Its `kind` identifies actionable Gates and `detail`
preserves the client message. `Other` is an opaque refusal; Package policy must not classify its text.

#### Position

`actor::position(ctx, &unit)` returns where a unit is at the transaction's time, as an `actor::Position`
with `x`, `y`, `z` and `orientation`. `point()` gives `(x, y, z)`. `dist_sq(&other)` and
`dist_2d_sq(&other)` give squared distances in yards.

- A unit on a leg, a creature or a Package Character, is at its Leg Position: the point the client draws
  on that leg.
- A unit of a [sleeping patrol](#sleeping-patrols) is where the timetable of its patrol puts it.
- Any other unit is at its stored position.

Use it wherever a Package means where a unit is: range, facing, a movement goal or progress along a leg.
The stored columns of a sleeping unit hold where it fell asleep. Those of a unit on a leg hold where the
unit was last written:

- for a creature, the leg's start, the last cell it entered or the last point where it came into or left
  a Character's sight;
- for a Character, the previous advance firing.

The call costs one primary-key seek, and a few more for a sleeping unit.

#### Sleeping patrols

In the open world, a patrol and its followers sleep while no Character, companion or camera is near
([schema](schema.md)). They are in no cell of the map, so a search by cell does not find them.

- A Package that knows the guid finds the row by guid and reads `actor::position`. The unit sleeps on.
- A Package that looks for creatures around a Character searches by cell. A Character that moves or
  fights wakes each patrol that comes within about 150 yards, so the search finds it.
- A Package that needs every creature of a map reads the partition with
  `by_cell().filter((map_id, instance_id))`, which returns sleeping units too, and asks
  `actor::position` for each. This reads the whole map, so do it rarely.
- A write through an operation of `actor` or through `WorldEntity::update` wakes the patrol first.

A Character that a Package controls wakes no patrol after it has stood still for 30 seconds out of
combat. A patrol then passes it asleep and does not attack it. If the Package wants that encounter, it
moves the Character.

#### Movement planning

`actor::movement::route_step` accepts the same arguments as `nav_step` and returns a `RouteStep`.

- Its `status` is `Complete`, `Partial`, `Blocked`, or `Direct` when navigation is disabled.
- `Complete` and `Partial` describe the planned route.
- `first_waypoint`, `expansions`, and `clipping` retain search and commit Gate evidence.
- `endpoint == from` means no movement was approved, even if a complete path was planned.
- A blocked search holds position.

Creature callers retain `nav_step` and its existing collision-gated fallback.
`actor::movement::LEG_MAX_EXPANSIONS` is the expansion cap `route_step` uses, so a Package can reserve
that work before selecting movement.

`actor::movement::coverage_generation(ctx, map_id)` returns the active complete coverage generation when
its Gate is enabled, or `None`. Include it with map and instance in deferred destination keys. A changed
generation invalidates a retained route decision; `None` preserves unknown coverage.

`coverage` is `Unknown` unless every consulted navigation cell matches the active complete manifest.
`VerifiedCells` names that generation and the number of checked cells. It proves only those cells'
derivation, not world coverage or the presence of imported terrain and client geometry. A Package must
measure actual position on later observations to establish advancement or arrival; the proposed
endpoint cannot establish either.

#### Sessionless Gates and movement

`actor::sessionless_action_gate(ctx, character_guid)` refuses a live Account Claim, an unavailable
Character or a Character with a World Session. It permits a missing live entity so the playerbots
Package can restore a body. Group admission also requires a live entity and current controller
consent. The Gate also refuses a Character with a pending Transfer Intent, with the kind
`TransferPending`.

`actor::sessionless_movement_gate(ctx, character_guid)` adds current controller consent and a live,
living body to that authority check. A pending cast or movement-suppressing crowd control refuses
movement. Call it before issuing a movement leg, including continuation between decision turns. The Gate
reads current state and does not cancel casts or change position.

`actor::stop_movement(ctx, actor_guid)` stops the current leg where the client renders the Actor and
writes the resulting position. If the body is absent, it removes the stale leg. The caller must check
its movement ownership before stopping a leg.

`actor::movement::emit_creature_path(ctx, mover, points, run)` sends the mover along a checked Route
Path and writes the row. A mover on a leg starts the path from the point that `actor::stop_movement`
would stop it at, so a renewal between two advance firings does not move the client back.

#### Restoring a body

`actor::restore_sessionless_body(ctx, character_guid)` returns an existing body or rebuilds a missing one
from an available Character row.

- It preserves released ghost state and removes the old movement leg when it rebuilds.
- Auras, timed Items, temporary enchantments, timed quests and rest that a departure stopped run on from
  there, as after a login.
- A Package also puts a new Character into the world with it.
- A Shard Start does not see a new Character whose body the Package inserted itself, so the downtime
  counts against it.
- A Character row with `health` 0 enters with full vitals.
- With no body, an absent or Transfer-fenced Character returns `None`.

The Package checks controller consent and pending Transfer Intent policy before calling.

#### Sessionless AreaTrigger entry

`actor::enter_sessionless_areatrigger` rechecks:

- the current body;
- the `area_trigger_route` volume;
- the exact existing dungeon instance lease;
- for a dungeon, another party member who is in the expected partition by live body or by certified
  partition record.

It applies the imported landing and records a completed Character Relocation in the same transaction. A
Character with a Raid Lockout of the map goes to its lockout's run instead of the expected one.

The returned id names that completed relocation. A repeat for the same controller generation,
AreaTrigger and destination, or that lockout's run, returns the same id while the Character remains in
the run it reached. Only the latest relocation remains.

A Refusal leaves the Character, Instance binding and relocation unchanged.

The following requests are refused:

- On a split Realm, a destination owned by another World is refused with `OtherPartition`. This
  synchronous verb does not queue a cross-Shard Transfer.
- With map assignments configured, a destination without an owner is also refused.
- A cross-map request is refused with `CannotAct` while a guild or Auction payment of the Character
  still awaits its Realm result.

These Gates run before Instance admission or a receipt write. No Transfer Intent or Escrow is created.
`area_trigger_route` exposes the source center and containment rule for candidate movement.

### Package Config

Package Config is an Operator-tunable value. It is seeded by `crate::package::ensure_config_default` and
edited with the `set_package_config` reducer without a republish.

### Package fixtures (debug only)

`crate::package::fixture` exists only in a Module built with `debug_reducers`. It holds the setup and
observation steps a Package's own debug fixtures need; `module/src/package_fixture.rs` lists them. A
Module built without `debug_reducers` has no such root. Every Release and every Module that `lyracore`
publishes is built with `debug_reducers`, so a Release contains code gated on it. A fixture reducer must
check its caller with `crate::package::require_operator`.

Name this root only from a Package file whose first non-blank line is
`#![cfg(feature = "debug_reducers")]`. The lint refuses it anywhere else, and no exemption clears it,
because a build without `debug_reducers` would compile that file without the root.

A Package Fixture can register `on_fixture_spell_cast` and `on_fixture_spell_impact` with `game_hook!`
in a debug-only file. Each observer receives the live event row immediately after insertion, including
its assigned ID. Filter cast events by kind to distinguish launch from start or interruption. These
observers are absent from a Module built without `debug_reducers` and from the Runtime Script catalogue.

### Package tests (test only)

`crate::package::test` exists only in a Module test build. It holds what a Package's own unit tests
need; `module/src/package_test.rs` lists it.

A source scan pins a chokepoint that no unit test can reach. Prefer a pure function and assert on it
wherever one exists.

Name this root only from a Package file whose first non-blank line is `#![cfg(test)]`. The lint refuses
it anywhere else, and no exemption clears it, because an ordinary build would compile that file without
the root.

### Tables

A Package declares its own tables with `#[table(accessor = pkg_<package>_<name>, ..)]`, the naming rule
`docs/schema.md` states. The Package name in the accessor is what keeps two Packages from colliding. The
accessor is also the table name Package Teardown empties, so the build refuses a Package table that sets
its own `name`.

Core table accessors and row types are named under `crate::tables`, for example
`use crate::tables::{game_world_entity, WorldEntity};`. `module/build.rs` generates the catalog from the
table declarations. A table its declaring file names in `crate::outside_table_catalog!` is not in the
catalog and not promised. The crate root re-exports the same catalog for Core and schema checks; a
Package uses the `crate::tables` path. `crate::CHARACTER_OWNED_TABLES` is the generated manifest of
character-keyed tables.

### Creature stat edits

Imported creature stats include rank. Core uses `game_creature_level_stats` for the selected level while
the template endpoints match those rows. Keep these Core-owned rows when editing a template. When an
edit changes the endpoints, Core interpolates template health and uses template damage and armor
directly, without another rank multiplier. A Hunter pet takes health, armor and damage from its level,
not from its creature template, so a template edit does not change them.

Templates without imported level rows, including Package-invented templates, supply base health and
melee damage. Core applies its rank multiplier to those values.

### Module roots

A Package may name these five roots. Each operation and type is a named declaration or re-export.

```
actor hooks package tables script_binding
```

`package::fixture` requires a file gated on `debug_reducers`. `package::test` requires a file gated on
`#![cfg(test)]`. These child paths retain the gates described above.

The [marker macros](#marker-macros), `CHARACTER_OWNED_TABLES`, and generated `pkg_*` modules also remain
available at the crate root. Arbitrary `game_*` or UpperCamelCase names do not qualify.

Every other crate root is internal and has no compatibility alias. Call the named Actor or Package
operation and import tables from `crate::tables`. The lint names the replacement when it knows one.

## The lint

`cargo test -p lyracore-source-scan --test package_api_lint` reads every Rust file under `packages/*/src/`
and fails when a path reaches a crate root outside the [list above](#module-roots). Core `src/` is never
linted. CI runs the lint with the Official Packages installed.

The lint is a lexical check, not Rust name resolution: it does not expand macros or follow a re-export
declared in another file. Spell every core dependency as `crate::<Package API root>`. Aliases, `#[path]`
and `include!` fail.

### Exemptions

A Package that genuinely needs a path off the surface writes the reason on the line that names it:

```rust
crate::weather::normalize_intensity(kind, 0.5) // package-api: exempt the Package clamps storm intensity as weather does
```

The marker clears that line and no other. There is no global toggle, and the reason is required. A bare
marker does not clear. Every exemption is a gap in this document; raise it with the maintainers so the
surface can grow or the Package can move off it.

An exemption cannot:

- enable a whole-crate alias or `#[path]`;
- clear a gated `package::fixture` or `package::test` path;
- clear the bare `crate::package` module.

## Runtime Scripts

A Runtime Script is Lua supplied from outside the core rather than compiled into it. It reaches a Shard
only through a Package's Script Artifact; there is no upload path. Its name lets a diagnostic identify
it. `docs/runtime-script-host.md` describes the Host that runs it.

### Package Events

A Package Event runs the same dispatch a core hook event runs, so a Package exposes one of its own
decisions to a Runtime Script without a new core seam. A Package fires its own event and reads back a
Script Answer with
`crate::script_binding::ask(ctx, event, actor_guid, target_guid) -> Option<f64>`. Core hook events reach
bound scripts on their own.

A Package must fire only events it ships; nothing enforces this. A script may bind only to a hook event
or to an event of its own Package, and the artifact parser enforces that against the artifact's own
Package identity.

### Event Binding and order

A script binds to a name from the Module's hook catalogue or to a Package Event of the shipping Package.
The author-time build refuses anything else. Several scripts may bind to one event. Lower priority runs
first and the script identifier breaks a tie, so every Shard runs one plan in one order.

### Script Answer

The first number returned in dispatch order is the answer. Later scripts still run and still stage what
they stage. With no answer (nothing bound, nothing returning a number, or every script failing) the
caller keeps its own fallback. The Package therefore works with no script bound.

### The Host

The Runtime Script Host gives each Invocation a fresh environment and a Fuel Budget, and contains every
failure.

An Invocation sees only:

- the allowlisted standard library;
- the event with its Entity Handles;
- the Host Operations `heal`, `send_chat` and `grant_xp`.

An Entity Handle carries no guid and no row, so a script can neither forge one nor name an entity the
Host did not resolve.

A successful Invocation commits its Staged Effects through core operations. Running out of fuel, a
misused Host Operation or any other failure produces a Script Diagnostic and discards every Staged
Effect. The diagnostic records the Runtime Script, the event, the failure kind (syntax, runtime or fuel)
and a truncated message.

### Script Artifacts

A Script Artifact holds the Package identity, the source hash, and one whole row per script: identifier,
name, Event Binding, priority, enabled state and Lua. A Runtime Script has no base import, so the Package
owns the whole row, and two Packages meeting on one row is a collision rather than a merge. Script
Artifacts and Package Deltas both live in `packages/<name>/data/.generated/`, told apart by a top-level
kind.

### Event Bindings

Each source file binds one named function to an event, for example `events.player.onLogin(welcome)`. The
function takes the event payload and may return a numeric Script Answer. Editor declarations come from
the catalogue in `datascripts/runtime-scripts/events.json`. Login and level-up guarantee
`event.player`; level-up carries its attained level in `newLevel`. Other fields follow each event's
declaration.

TypeScript is the supported source language. In 0.1 and 0.2, Lua source files and the older `@event`
and `@id` directives still build, and 0.3 removes both. The Module keeps running Lua, which the
toolchain emits.

### Script Identities

The toolchain records numeric IDs in the Package-root `script-ids.json`, keyed by source-file stem.
Commit it with the sources and Script Artifact.

- Renaming a function keeps its identity.
- A source-file rename creates a new identity.
- Deleted entries remain reserved.

Existing Script Artifacts and legacy `@event`/`@id` directives supply migration IDs, and the toolchain
reserves recorded and legacy IDs across the enabled Package Inventory before it allocates new ones. A
conflict between recorded IDs names both owners and requires reconciling their published identities; the
compiler never silently renumbers them.

### Runtime Script Toolchain

Bun, `typescript-to-lua`, the Lua parser, event catalogue, generated declarations and emitter live in
`datascripts/runtime-scripts/`. They run only at author time. The emitted Lua captures the declared
function and calls it with the event in one Invocation. An Operator can install the prebuilt Script
Artifact. See [Runtime Script authoring](../packages/README.md#building-source) for examples and
migration.

## Package identifier ranges

Each Import Family that lets a Package insert rows owns one Package Identifier Range, and the spell
family also owns the Package Form Range. `crates/lyracore-package-delta/src/ids.rs` holds the numbers. A
band's floor sits two decimal orders above the highest identifier a real client holds for its tables,
clear of every reserved band. An apply clears the whole band before it writes.

`lyracore packages apply` applies only `game_spell` and `game_spell_effect` claims and Script
Artifacts, and refuses to run while an enabled Package claims another table. There is no supported way to
apply claims on other tables to a Realm. The sections below also give the rules for those tables.

The Operator Spawn Range, 14,000,000 to 14,999,999, is not a Package band. It holds the creature and
gameobject spawn identifiers that the [Operator Content API](./operator-content-api.md) allocates. It
shares its numbers with the Package Spell Metadata Range, but a spawn identifier and a
`game_spell_learn.id` never meet. It sits below the Package Creature Range because a creature spawn
identifier must fit 24 bits.

### Script

No client and no import holds a Runtime Script identifier, so the band has no real data to clear and
sits below every reserved band rather than above one. It is the whole of `game_script` by construction,
which makes a script apply a total reconciliation.

### Spell

The band sits two decimal orders above the highest real client spell and above every reserved band, so an
inserted spell never collides with imported or fixture data. It is the worked example the other bands
follow.

### Quest

- `game_quest_template` and every child table (`game_quest_text` and the rest) are Package-owned exactly
  when their quest is, so one band covers the whole family.
- A quest is shareable only when its `game_quest_flags` row holds the shareable bit (`0x8`), and absence
  means no flags.
- A Package that inserts a quest may also insert that row, keyed by `quest_entry` and carrying the whole
  `flags` value, to make the quest shareable. The whole value reaches the quest details sent to the
  client.
- A Package may update the `flags` of an imported quest, but cannot insert a row for one. The base import
  writes a flags row for every quest it imports, so an update needs a Realm whose quests were imported on
  or after 2026-11-04. A quests reimport restores the base flags before the Package replay writes its
  claims.

### Loot

A loot table's owner can be an imported creature, gameobject or zone, so the band checks a loot row's own
identifier. The four loot tables (pickpocket, gameobject or chest, skinning, fishing) share the band;
each has its own primary-key space, so they cannot collide.

### Casts

- `game_creature_cast` has no insert band. It and `game_creature_spell` hold a creature's Flat Cast.
- A creature whose entry has a row in either casts from those rows and not from its imported
  [Spell List](schema.md#creature-spell-lists), so a `game_creature_spell` claim replaces the list of
  that creature.
- The `casts` import writes no `game_creature_cast` row, so an `update` claim on that table finds only
  the row of an Operator template. The import deletes the others before it replays the claims.
- A Package can update an existing `game_creature_spell_list` link or insert one for a Package creature.
- It can update slots or insert `game_creature_spell_list_slot` rows with packed ids in the Package Cast
  Range. The key is `list_id * 8 + slot - 1` for slots 1 through 8.
- Apply the creature and spell templates before the casts.

### Trainers

Trainers follow the loot shape. The curated trainer overrides at 5,200,000 (`CURATED_TRAINER_ID_FLOOR`)
are a reserved band this range clears, not a Package range.

### Gossip

One band covers `game_npc_text`, `game_npc_text_slot`, `game_gossip_option`, `game_gossip_menu_profile`
and `game_gossip_menu_profile_option`. `game_gossip_menu` has no band: its key names a creature
template, so every insert on it is refused. A satisfied World Source conditional greeting overrides a
Package's `game_gossip_menu` text, and a Package cannot change the conditional greeting tables.

### Globals

The band covers `game_graveyard_zone`, `game_createinfo_spell` and `game_createinfo_action`. The other
four tables have no band because no Package may invent their keys:

- `game_class_level_stats`, `game_level_stats` and `game_start_position` key on a race, class and level
  the client fixes;
- `game_areatrigger_teleport` keys on an `AreaTrigger.dbc` trigger id.

### Spell metadata

`game_spell_chain` and `game_spell_proc_event` key on a spell identifier, so an insert there takes the
Package Spell Range. A `spellmeta` apply refuses a row whose `game_spell` row does not exist. A `spell`
apply that removes the spell leaves the metadata row until the next `spellmeta` import.

### Creatures

A creature spawn's durable guid packs the template entry and the spawn identifier into 24-bit fields, so
the whole band must fit inside one. The seeded creature fixtures at 51,000 to 51,999 are
Fixture-Reserved Identifiers no Package may tune. `game_creature_waypoint` is not claimable: it names
its creature by spawn guid and carries no map, so a Spatial Claim on it could not be routed.

### Gameobjects

Template `entry` and trap `entry` share one identifier space on purpose: a trap row describes the
template of the same entry. The gameobject pool tables (`game_gameobject_pool`,
`game_gameobject_pool_member` and `game_gameobject_pool_link`) are not claimable, because the
`gameobjects` import owns their rows.

### Form

The band is a Form's own id space, so a Form, its passives (`game_form_spell`) and its rows in spells'
Form Sets (`game_spell_form`) are Package-owned exactly when the Form is.

- A Package may tune an imported Form's columns but not add passives to it.
- `alliance_display_id`, `horde_display_id` and `display_scale` set the Form's model: a Character of the
  Horde takes the Horde model, every other unit the Alliance one, and 0 keeps the unit's own model.
- A passive's `required_spell` and `amount_spell` put conditions on it
  ([Forms](./schema.md#forms-modulesrcform)).
- A spell's DBC masks own its Form Set rows for every other Form, so a `game_spell_form` claim always
  names a Package Form.

After its writes, the apply refuses the plan when:

- a Form's `spell_id` has no `A_SHAPESHIFT` effect for that Form, or its power rule or power type is
  unknown; power type 255 shows the unit's own pool;
- a Form's `natural_attack_ms` is not zero and is under 500 ms;
- a Form's `display_scale` is not finite and positive;
- a Form in the plan, or any Form whose `entry_chance_spell` is a Package spell, names an
  `entry_chance_spell` that does not exist after the plan;
- a plan row gives a spell an `A_FORM_ENTRY_CHANCE` effect while the spell lacks
  `SPELL_ATTR_EX2_ALLOW_WHILE_NOT_SHAPESHIFTED` in `attributes_ex_2`, since its passive would end with
  the Form and miss the next entry;
- a passive carries `A_SHAPESHIFT`, or is not a passive spell. A passive with a `required_spell` or
  `amount_spell` may instead name a permanent spell (duration 0 or -1), as Leader of the Pack 24932 and
  the Heart of the Wild effects are;
- a plan row writes an `A_SHAPESHIFT` effect, on any spell, that names a Form with no `game_form` row;
- a plan row that updates any spell's effect leaves a Form's `spell_id` spell with no `A_SHAPESHIFT`
  effect for that Form, whether or not the Form's own row is in the plan;
- a Form's `spell_id` names a Package spell the plan leaves out, or one that no longer enters the Form,
  whether or not the Form's own row is in the plan. `lyracore packages apply` replays the `spell` base
  import first, which returns an updated imported Form to its base `spell_id`, so this refusal fires only
  for a plan applied without that replay;
- a passive or Form Set row names a missing spell or Form, or a passive names a missing `required_spell`
  or `amount_spell`.

### Follow-up Cast

`game_spell_follow_up` names the spell a caster casts at each unit its spell hits
([follow-up casts](./schema.md#follow-up-casts)).

- A row is Package-owned when its `spell_id` or its `follow_up_spell_id` is a Package spell. So a Package
  may give its own spell any follow-up, and give an imported spell a follow-up that casts a Package
  spell.
- A claim on an imported spell that names an imported follow-up spell is refused, because the import owns
  those rows.
- The spell import deletes every follow-up of an imported spell, a Package's included, and the Package
  reapply writes it back. When the import gave that spell a follow-up of its own, the reapply refuses the
  Package row and writes nothing.
- After its writes, the apply refuses a row whose spell or follow-up spell does not exist.

### EventAI

The band covers `game_creature_ai_broadcast_text.id`, `game_creature_ai_summon.id` and
`game_quest_event_requirement.id`. The family's scripted definitions are not claimable: a definition
carries a creature's whole rule set as a nested payload, which no claimed column can state. Reaching a
creature's rules from a Package remains a named gap.
