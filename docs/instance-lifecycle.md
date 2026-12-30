# Instance lifecycle

`module/src/instance.rs` owns dungeon leases, Character bindings, population, and removal timers.
Instance zero is the open world. SpacetimeDB allocates `game_instance.instance_id` from one.

`resolve_or_create_instance` handles dungeon Area Trigger entry. It resolves the Group's live
Instance first, then the Character's live binding to a solo run, then creates an Instance. A run
belongs to the Group that entered it, as in vmangos `DungeonMap::BindPlayerOrGroupOnEnter`. A
binding to a Group's run never routes a Character outside that Group: after leaving the Group,
or after the Group disbands, the Character enters a fresh run alone or its new Group's run. A
member who enters its solo run while its Group has no run of that map gives the run to the Group.
Adoption refuses a run when the Group already has a live run of that map on the same Shard. It
cannot see the Group's runs on other Instance Shards, so on a split Realm a member standing in a
disbanded Group's run can still give that run to a Group whose run is on another Instance Shard.

A solo run has `party_id` 0. Its `holder_guid` names the Character that holds it, or 0 when no
handover gave it a holder; such a run routes whoever is bound to it. A binding to a solo run that
another Character holds does not route, also when that binding came with the Character on a
Transfer. A Character may stand in its Group's run, or in a solo run that it or a member of its
Group holds; a solo run without a holder sends nobody home. `holder_guid` is not swept with its
Character, because the Transfer cascade runs the deletion sweeps whenever the holder leaves the
Instance Shard. A deleted holder's run routes nobody, no other Character can reset it, and it is
reaped when empty. A run changes owner at three moments,
as in vmangos `Group.cpp`:

- When a Group forms, the leader's solo runs become the Group's (`Player::ConvertInstancesToGroup`).
- When the leader changes, each Group run of a map where the new leader holds a solo run passes to
  the old leader as its solo run. When the old leader holds one of that map, or its Character is
  not on this Shard, that run is reset instead. The new leader's solo runs then become the Group's (`Group::_setLeader`). The remaining
  members are checked for Instance Removal again.
- When a Group disbands, the Group's run the last member stands in becomes that member's solo run
  and its other bindings on that Shard are dropped (`Group::Disband`). That member gets no
  Instance Removal.

`hand_runs_to_leader` and `hand_run_to_survivor` do this on the Shard that runs the Group change:
the Group plane on one Shard, and each World Shard when it applies the Group projection on a split
Realm. A Shard changes only the runs and bindings it holds, so on a split Realm a formation or
leader-change handover needs the run and the leader's binding on one Shard. The disband handover
runs on the Instance Shard where the last member stands, and records it as the holder there. The
Package fixture mirror `sync_group_mirror` names no last member and hands over nothing.

A Character who joins a Group without leading it loses its bindings, except for the map it stands
on, as vmangos `Group::AddMember` resets a joining member's runs. The Group plane does this on one
Shard; on a split Realm the World Shard that holds the Character does it when the Group projection
first names it a member. Teardown deletes the bindings on the Shard that hosts the Instance. On a
split Realm the Character's copy on its World Shard stays until its next entry to that map deletes
it.

A Shard that projects the join while it has no Character row of the joiner records the projection's
membership revision in `game_group_join_reset`. A Shard that keeps the rows behind a Transfer fence
resets them at once. The marker survives the Transfer cascade. The Transfer blob carries the
membership revision the source had applied to the Character, and the import resets the arriving
bindings only when the marker is newer: a source that had applied the join reset the runs itself,
and the bindings it sent are newer than the join. Leaving the Group or the Realm
clears the marker. A dungeon admission carries the source's Group at queue time. When the snapshot
the Instance Shard applies names another Group that the Character does not lead, the Instance Shard
drops the carried binding before it routes, so the Character enters that Group's run.

The known gaps in `conformance/features/world/map_and_trigger_rules.toml` record where dungeon run
ownership differs from vmangos.

`create_instance` builds creature entities from the map's authored spawn rows and makes copies of
doors, buttons, chests and goobers. Templates and authored spawn rows are shared. With
`game_config.hosts_instances` off, it creates only a lease. The flag is on by default.

The Operator reducers `ensure_instance` and `evict_instance_population` create a lease with a given
id and remove an Instance's population while keeping its lease. Outside tests, only the debug
Package fixture `admit_to_instance` calls `ensure_instance`.

The global creature tick covers every Instance without a dedicated tick row. Operators may arm one
for a different cadence.

`reap_instances` observes player occupancy once per minute. It stamps an empty Instance and reaps it
after `INSTANCE_EMPTY_REAP_MICROS` empty, or on the next empty observation when `reset_requested` is set. Re-entry
clears the stamp. Teardown removes population, encounter state, the dedicated tick row, Character
bindings, and finally the lease.

A raid that somebody is still bound to is unloaded instead of torn down, and a Shard Start unloads
every run, the dungeons too ([ADR 0013](adr/0013-volatile-tables.md#5-creatures)). An unloaded run keeps
its lease, its bindings and its finished encounters. `game_unloaded_run` holds what else must outlast
the population: the respawn times and the emptied chests. `load_run` brings the population back when
a Character enters, through the portal, by a summon or by a login inside the run. Whatever else was
changed there is as new, so a partly looted chest is full again.

`loot::reap_corpse_loot_family` removes a Loot Source's loot. It first resolves the source's open
Loot Rolls as if their deadline had passed, so a missing vote counts as Pass. A winner who is in the
world gets the item. A passed item, or one the winner cannot carry, goes with the rest of the loot.
Instance teardown, encounter reset and every creature or GameObject despawn remove loot this way;
creature corpse decay waits for open rolls to end first. On a despawn vmangos does the same:
`Creature::RemoveCorpse` stops group loot before it clears the loot. When a map unloads, vmangos
`Group::CountTheRoll` drops the roll without a result, so resolving it at Instance teardown is a
deliberate deviation in the `loot_collection` Feature Ledger entry.

Teardown keeps player corpses, as vmangos keeps a resurrectable corpse when its map unloads
(`Map::UnloadAll`). After a wipe and a reset, the ghosts therefore revive at the entrance and enter
the new run alive. On a Realm with an Instance Shard, the entrance revive does not reach such a
corpse; the `death_and_resurrection` Feature Ledger entry records this gap.

Each Instance copies its selected source spawn rows and waypoint routes. The copies own their death and
respawn timers, movement home, and life sequence. Reaping an Instance deletes those copies,
including dead creatures awaiting respawn. Imported dungeon and battleground source rows stay
dormant at instance zero. An Instance copies every GameObject of its map, whatever its type.

Dungeon exits and graveyard release use imported Area Trigger, area, and graveyard metadata.
On login, the saved run must still match the Character's personal binding or, if none exists,
the current Group's binding. This also covers a member removed while offline. A stale save uses
the exit to the map's ghost entrance continent. Naxxramas has a fixed exit in the Eastern
Plaguelands. Without an exit, the server tries the entrance and then the Character's home.
The small fixture keeps its Deadmines bootstrap fallback.

A run admits players up to its map's imported `player_limit`, as
vmangos `DungeonMap::CanEnter` does; GMs enter a full run and do not count. A refused entry gets
`SMSG_TRANSFER_ABORTED` with `TRANSFER_ABORT_MAX_PLAYERS`. Group size does not limit entry. A map
whose imported `game_map.map_type` is 2 (raid) admits only a member of a Raid or a GM.
`world::teleport_gate` refuses every other teleport into it. A refused Area Trigger, summon or remote
Instance admission sends `SMSG_RAID_GROUP_ONLY` with no countdown and error 1.

Creature copies set `INSTANCE_POP_LOW_BAND` (bit 23) in the low field, and skip any guid that a
spawn row or entity already holds.

A Character standing in a Group's dungeon Instance without membership, or in a solo run that
neither it nor a member of its Group holds, and that no [Raid Lockout](#raid-lockouts) of its own
names, gets a removal timer (`INSTANCE_REMOVAL_MS`).
`reconcile_instance_removal` runs when membership or location changes, including login and Group
projection. `expire_instance_removal` checks the rule again before moving the Character home.

All tables are private.

## Battlegrounds

`module/src/battleground/` runs battlegrounds as vmangos does at d9173eca. `queue.rs` is the
Battleground Queue, `battle.rs` one battleground from its creation to its last Character's return,
and `rules.rs` the interface a battleground type implements. `warsong.rs` is Warsong Gulch and
`arathi.rs` Arathi Basin; `rewards.rs` holds the honor, reputation and Marks both give. A new type
implements `Rules` and gains an arm in `rules::of`. `alterac.rs` handles Alterac Valley nodes,
mines and reinforcements. Its quest counters and supply displays live in `alterac/turnin.rs`.
[Battlegrounds](schema.md#battlegrounds) describes the tables.

A battleground is an Instance of its map with no Instance Lease. The queue creates it through
`create_instance` when both sides of one level bracket hold the type's minimum, and
`game_battleground` keeps its state under the Instance id. Creation binds the Instance copies of
the map's Battleground Event spawns, and the rules hide what the battle starts without. A Shard
that hosts no Instance populations starts no battleground. The tick tears the Instance down once
nobody is inside, nobody holds an invitation and no living pet of a Character stands in it; the
Instance reaper does not wait for it.

Only a Character with a place in a battleground enters its Instance. `teleport` and
`teleport_gate` refuse a battleground map to any other Character before a packet goes out, as
vmangos `Player::TeleportTo` does, and a Character inside a battleground cannot summon. The
Operator's `debug_teleport` passes the Gate, and a Character it left on the map moves within that
partition. While it is inside, a Character holds the PvP Flag on any Realm type. A door or button
that a Battleground Event shows and hides opens only when the battleground opens it.

One scheduled table, `game_battleground_tick`, drives every deadline once a second. It exists only
while a queue entry or a battleground does. The deadlines are in `battle.rs` and `queue.rs`. When a
queue changes, free places of running battlegrounds fill first, newest battleground first, in join
order; two Groups of six or more that fit meet each other before the entries ahead of them. At the
end the scoreboard is kept as it stands, and every Character is revived, leaves combat, earns its
Mark of Honor and loses control of its movement.

A Character leaves its battleground when it asks to, when it goes AFK, when it teleports to another
map or Instance by any means, when its World Session ends, and when it is deleted. Leaving a
battleground that has not ended applies Deserter, except for a Character the battleground removes
and one in GM mode. Staff can enable or disable that mode with `.gm on` or `.gm off`.
It lasts through local world ports and ends at logout or Shard transfer. Each queue place stores where the Character stood when it
joined, or a dungeon's graveyard outside, and the Character returns there, or to its home when that
place refuses it. `world::relocate` reports the teleport, so no caller needs its own check. A
Character whose World Session ends keeps its queue places for 60 s. A Character enters not AFK.
A Shard Start ends every battleground without a winner or a Deserter, and whoever was in one is
alive where it queued.

A world port into or out of a battleground removes a living pet before the Character leaves.
Hunter pets use their existing save. A permanent summoned pet's entry, spell and vitals travel
with its owner until world entry, so the old Instance can close while the client loads.

Each side has a temporary `game_group` raid. Its membership and subgroup slots live on
`game_battleground_player`. The first arrival leads until a party leader arrives or the raid
chooses a new leader. Spells, party Auras, loot, ready checks, marks and raid management use
that raid. The last departure removes it. The original party retains its membership, invites,
loot-method settings and `/p` and `/raid` chat. Its roster reappears when the Character leaves.
Inside, a request to leave or convert the original party does nothing and uninvite is refused.

A Character that releases its spirit goes to its side's graveyard inside the Instance and loses no
durability. A ghost within 20 yards of its side's spirit guide revives at full health with the
next wave. It can reclaim its corpse only while the battle is in progress, also at full health.

A kill inside a battleground pays honor through `honor::character_died` like any other kill; the
attackers of one side share it as their Battleground Raid, not as their own Groups. The
scoreboard counts kills as vmangos `BattleGround::HandleKillPlayer` does, whatever honor the kill
paid: the killer gets a killing blow and an honorable kill, and each side mate within 74 yards an
honorable kill. `rewards::grant` gives the bonus honor of a Warsong Gulch capture and win, and
of an Arathi Basin win and every 330 resources, by level bracket through `honor::award_bonus`;
the scoreboard shows what was added. A Warsong Gulch capture gives the side 35 reputation, and
every 200 Arathi Basin resources 10. At the end the winners, and the losers of a battle that lasted
ten minutes from the first arrival, earn the Marks of Honor of the template's win or lose spell.
The Marks that the bags cannot hold come from the battlemaster by mail 15 minutes later. The
holiday amounts are not given: Game Events carry no holiday.

After the end a Character casts nothing: `native::cast` answers every cast with
`SPELL_FAILED_DONT_REPORT`. `SMSG_CLIENT_CONTROL_UPDATE` takes its movement at the end, or on
arrival after it, and the teleport out gives it back, as in vmangos.

Arathi Basin keeps each node's state in `game_arathi_node`. An open-lock cast at a locked
GameObject a battleground holds is a timed cast through the spell path; `game_battleground_opening`
names the GameObject until `battleground::complete_opening` hands it to the rules as the cast
completes. A claim or assault makes the node contested for a minute; the side that held it before
can win it back at once. Each node's Battleground Event variant is its state. A ghost goes to the
nearest node its side holds, else to its side's start graveyard, and a ghost waiting at a spirit
guide that goes is released again. Holding four or five nodes gives the Control quests' event
credit. The rules make fifteen buffs, three a node, and show one a node when the gates open.

On a split Realm, assign all offered battleground maps (30, 489 and 529) to the same World
Shard with `operator_set_map_owner` on the Realm and every World. That host needs Instance
populations, the battlegrounds Import Family and the maps' World Source. The other Worlds need
the queue templates, battlemasters and entrances. With no map assignments the single default
World runs the queue locally. Conflicting battleground owners disable the offer.

The Character's World checks the battlemaster or portal. Peer Call 68 takes the request through
the Realm, which checks the World Session and supplies the original Group's roster and eligibility
from its party reports. The map owner runs the shared queue and all matches. This keeps each
Character's slots, invitations, switches and running match capacity in one transaction. The Realm
routes remote queue updates to the current World Session and reports when a session ends.

An accepted remote invitation reserves its seat for a World Port for up to 60 seconds. The host
sends the side's start to the accepting World Session. Transfer import checks the source World,
connection, Character, map, Instance and deadline before exchanging the seat for participation.
A refused port releases the reservation and keeps the invitation until its original deadline.
The normal World Port acknowledgement joins the raid. Leaving uses the queue's return map and
the existing Transfer route back to its owner.

## Dedicated Instance Shard

A multi-Shard Realm assigns its dungeon maps to one World Shard with
`operator_set_map_owner`, using the same ownership records on the Realm and all World Shards.
Every Instance Shard needs the dungeon World Source and `hosts_instances` enabled. Continent
Shards need the entrance Area Triggers. The fixed map owner remains the default for legacy bindings;
additional hosts use the allocation configuration below.
Existing multi-Shard data needs the reviewed migration described in [danger zones](danger-zones.md).

For a remote dungeon, `native::instance_shard::enter` queues admission before teleport. Entry,
admission and their answer travel as [Peer Calls](architecture.md#peer-calls) of the Instance kind
(11). The Realm checks the source World Session and supplies its current Group snapshot. The
destination applies that snapshot, checks the map's player limit, resolves the party lease or
personal binding, and creates population there when needed. A sixty-second admission reservation
keeps the lease occupied until Transfer import. Admission refusal leaves the Character on its source
Shard. A Realm Shard or an Instance host that refuses the call, or cannot run it, ends the entry
refused at once with "Unable to enter that dungeon", not at the sixty-second deadline. A raid's
Group snapshot is tens of KB; an admission over the
[Message Ceiling](danger-zones.md#peer-message-ceiling) is refused the same way. A reply must match
the pending request and connection, and the Character must still be inside the entrance Area
Trigger.

Package relocation uses the same allocator and admission reservations without a World Session. The
Realm checks Package authority and directory ownership; the source checks its saved consent revision
and entrance before departure. Import names the exact admission request as well as the Character and
Instance. A Package body is restored only after Transfer release. The `package-transfer` Native Host
check covers Package Group entry, binding reuse, exits and restart settlement.

The source starts its existing teleport and Transfer after admission. The destination requires a
live reservation for that source, Character, connection, map and Instance before accepting import.
Import consumes the reservation, binds the arriving Character and restores its Group projection.
The imported Character has no world entity until its Handoff is adopted, or, for a Package
Character, until Transfer release restores its body. Until then the Handoff or the Package arrival
keeps the Instance occupied, so a reset or the reaper cannot take it while the Character loads.
Admission also clears its empty stamp.
An expired admission cannot create an unfenced arrival: import refuses and the existing Transfer
abort restores the source position.

Dungeon exits use map ownership to Transfer back to the continent. Personal bindings, including
their hosting Shard, travel in the Character manifest. A binding whose Instance was reaped is ignored on the next admission. Logging
back into a reaped Instance resolves the existing entrance or home fallback and Transfers to that
map's World Shard before sending the login sequence. The Character is never entered at Instance
zero on a dungeon map as an intermediate step.

The `instance-shard` Native Host check covers party entry, separate solo runs, party chat across
the portal, exits, binding reuse, reconnect, reaping and admission refusal on a disposable Realm.

## Allocation across Instance Shards

`operator_set_instance_host(map_id, world, accepting)` registers a dungeon host. Repeat the same
configuration on the Realm and every World, and list all participating Shards as peers of one another.
Keep the original `operator_set_map_owner` record: it identifies the host of old bindings whose
`world` column is null. Without registered hosts, fixed-map routing still applies.

The Realm creates an Instance Placement for each Group or solo Character and dungeon map. New
placements take turns across accepting hosts. Concurrent Group arrivals resolve the same durable
placement. An existing personal binding selects its host when there is no Group placement; a Group
placement takes precedence over a member's separate solo run. The Instance Shard still creates the
local lease and checks capacity. Instance ids can coincide on different Shards: a binding's `world`
field, map and Instance id identify its destination together.

Set `accepting` to false to stop new placements on a host. Existing placements and personal bindings
continue to enter it, including fresh runs after a reset. This is a drain of new placements, not an
automatic evacuation. An unavailable assigned host refuses entry; it never creates a second copy
of the run elsewhere. Adding hosts does not move existing placements. Group disband removes its
placements; Character deletion removes that Character's solo placements. To retire a host, first resolve
its remaining Characters, bindings and placements with gameplay closed.

Admission, Group snapshots, world-port Transfer, reconnect, reaped-instance return and reset replies
all recognize registered hosts. Entry to another dungeon on the same host stays local. Group,
guild, profile and Realm-query fan-out includes every registered Instance Shard. The admission
reservation protects a local world port until arrival, just as it protects a remote Transfer.

### Upgrade an existing Realm

The `world` column on `game_instance_binding` is nullable; old rows use the unchanged default map
owner. `game_instance_host` and `game_instance_placement` start empty. Close gameplay and drain
Transfers and reset requests before you publish.

### Add Instance hosts

The Realm records a Group's placement only when a member enters a dungeon whose map has a
registered host. A grouped run that started before the map had a host has no placement. The Group
placement overrides each member's binding, so a member without a binding who enters first can put
the Group on a second copy of the dungeon. No reducer adopts a live run: this procedure replaces
`operator_adopt_instance_placement`, which [ADR 0010](adr/0010-peer-call-channel.md#11-deletions-that-need-no-design)
removed. Add hosts with gameplay closed and no grouped run left on the map:

1. Close gameplay and keep it closed until this query returns no rows on the World Shard that owns
   the map:

   ```sql
   SELECT instance_id FROM game_instance WHERE map_id = <map> AND party_id != 0
   ```

   The reaper removes a run `INSTANCE_EMPTY_REAP_MICROS` after it empties, or
   `INSTANCE_LEASE_REAP_MICROS` after it on a Shard whose `game_config.hosts_instances` is off.
2. On the Realm Shard and on every World Shard, call `operator_set_instance_host(<map>, <host>,
   true)` for each host. Register the map owner too if it should keep taking new runs. A World Shard
   that owns the map handles an entry itself unless it has a host row for the map, so every Shard
   needs every row.
3. Wait until `game_peer_report_replay` and `game_peer_report_key` on the Realm are empty. A host
   that was not a World Shard of the Realm before receives every Group Character, guild,
   membership, profile and Package invitation through [Peer Reports](architecture.md#peer-reports)
   once its first host row is set, so `operator_report_character_profiles` and
   `operator_report_realm_guilds` are no longer needed here. Each new run goes to the accepting
   host chosen least recently, so disposable solo Characters that enter in turn reach each host.
   Check their Group and guild projections there, then reopen gameplay.

Solo bindings need no placement: an entry with a binding goes to the bound Shard. Group admission
carries the Realm snapshot. Preserve captures of leases, bindings, population identities,
Characters and inventory through this update.

## Manual resets

`CMSG_RESET_INSTANCES` resets eligible normal dungeons. A solo Character selects its bindings;
a Group leader selects the Group's leases, including a run the leader has not entered. Other
members cannot reset the Group. Raid maps are excluded. A Group member who is offline prevents
the reset. These rules follow the pinned [request handler](https://github.com/vmangos/core/blob/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/game/Handlers/MiscHandler.cpp)
and [Group reset behavior](https://github.com/vmangos/core/blob/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/game/Group/Group.cpp).

On a split Realm, the source snapshots personal bindings into the ordered Group command stream.
The Realm checks the current World Session, leadership and member presence, then sends its Group
snapshot to the Shards that own the dungeon maps. The Instance Shard applies the versioned snapshot
and refuses a reset if a newer projection has changed the caller's Group or leadership. It checks
occupancy in the same transaction that sets `reset_requested`: players, admission reservations,
Transfer fences and imported Characters not yet in the world all protect a run. The single-Shard path uses the same reset rules locally.

A Transfer reports the member offline from its source Shard, and the destination reports it online
only after its client is in the world there. The Character directory moves before the destination
releases that client, so the source's report can be stale while the member stands in the world. The
Realm therefore counts a member online while its World Session lives on a World Shard other than
the one that reported it offline, the rule [Groups across World Shards](architecture.md#groups-across-world-shards)
gives for every Group reader. A member still loading into the dungeon keeps the reset refused
through occupancy. The `moved_member_counts_online` Deliberate Deviation in
`conformance/features/world/instance_reset.toml` records where this differs from vmangos.

Accepted leases immediately stop admitting Characters. The existing reaper removes their population
and bindings on its next empty observation. A stale binding carried by a Character on another World
is ignored at the next admission; that entry creates or joins a fresh run. Resetting one run does
not reset other solo runs on the same map.

Each selected lease returns `SMSG_INSTANCE_RESET` on success or `SMSG_INSTANCE_RESET_FAILED` for
occupancy or an offline member. Delivery failures return an unavailable notification. Replies are
restricted to the requesting Character and connection on the source World. Requests and replies
expire after sixty seconds, and unavailable requests are not retried automatically. A Transfer or
reconnect can therefore lose a notification without undoing an accepted reset.

Reset work and its results travel as Peer Calls of the Instance kind. A reset target that refuses
the call or cannot run it answers the source unavailable at once, and the other targets answer as
usual. Reset bindings include their hosting Shard; drain the kind's calls before upgrading their
internal payload ([Instance outbox removal](danger-zones.md#instance-outbox-removal)).
IDC signatures and Host delivery layouts are unchanged. Raid maps reset only through the
[Raid Reset](#raid-lockouts).

## Raid lockouts

A creature whose template carries `LOCKS_RAID` (vmangos `LOCK_TAPPERS_TO_RAID_ON_DEATH`) saves its
raid run when it dies to a player, a player's pet, or itself with a Loot Tag. Everyone inside then
takes a Raid Lockout to that run and gets `SMSG_INSTANCE_SAVE_CREATED`. A Character that arrives in
a saved run on its own Shard, by a teleport that succeeds or at login, takes one too, as vmangos
binds in `DungeonMap::Add`. A lockout stays with its run until the reset; no later kill or entry
moves it. Every teleport into the map, a summon included, lands the holder in its own run, as
vmangos `MapManager::CreateInstance` does, and is refused when that run is gone. A lockout routes
its holder back to the saved run before any Group or solo run, on both Area Trigger paths, and keeps
it there outside the Group. The reaper keeps a saved run until the Raid Reset.

A new leader's lockouts become the Group's runs, and the Group drops a saved run that the new
leader holds no lockout to, as vmangos `Group::_setLeader` and `Player::ConvertInstancesToGroup`
do. The dropped run goes to no one; its holders still reach it through their lockouts.

A raid map whose `reset_delay` is N resets every N days at 04:00 UTC, counted from the Unix
epoch, so the seven-day raids reset on Thursdays. vmangos counts from its first start; only the
phase differs, and every Shard keeps the same schedule. One `game_raid_reset_schedule` row per map
warns the raid inside an hour, fifteen and five minutes before. A minute before the reset, as
vmangos does at `RESET_EVENT_INFORM_LAST`, it deletes the map's lockouts and saves, marks its runs
for reset and sends the Characters inside home. `CMSG_REQUEST_RAID_INFO` and the welcome on
entering a raid report the seconds to the reset itself.

The row stores its wait as an interval, which SpacetimeDB counts from its beginning again after a
restart. Shard Start and the repair after a publish therefore set each wait to what is left of it. A
reset that passed while the Realm was down runs at once, as vmangos does in
`DungeonResetScheduler::LoadResetTimes`.

On a split Realm each Shard resets its own runs on the same schedule. Lockouts travel with Transfer
and lapse on read once their reset has passed. The Instance Shard admission runs before they
arrive, so a lockout does not route a remote entry; the Character takes a lockout when it enters
the world in a saved run there. The `map_and_trigger_rules` Feature Ledger entry records this and
the other split-Realm gaps.
