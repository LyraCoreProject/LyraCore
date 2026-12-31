# 0013. Keep simulation state in Volatile Tables

Accepted, 2026-12-22. Stages 1 to 4 (§8) are built.

Before this change, SpacetimeDB logged every row change, including the creature simulation. A
full-world Realm with almost nobody in it logged 0.88 MB/s on 2026-12-22, and 79% of that was
`game_world_entity`: one creature update logs 1,088 bytes, the old row and the new. That fills a
1 GiB log segment in 20 minutes, and each new segment forces a snapshot of about 2.1 GB. vMaNGOS
keeps the same state in memory. After a restart its creatures stand at their spawns.

**LyraCore writes durably only what must survive a restart.** The rest lives in Volatile Tables: the
same database, the same transactions and the same subscriptions as before, but no commit log and no
snapshot. After a restart they are empty, and the Module rebuilds the world from spawn data.

## Rulings

- Creatures return to their spawns. They lose position, movement, AI state, threat, combat, taps
  and timers. A dead creature stays dead until the respawn time recorded on its spawn row, even
  in an Instance (§5). This also protects rare spawns and world bosses.
- Realms from before 0.1 start fresh. There is no migration or upgrade in place.
- The transaction that changes what a player owns or earns saves it durably. This covers money,
  Items, XP, level, quest progress and credit, mail, guild state, spells, reputation, permanent
  pets and player corpses. A periodic save alone would lose or duplicate rewards.
- A decided reward is due by the next world entry (§6). Whenever a creature corpse disappears,
  the winner of an Item still on it gets it by mail. vMaNGOS loses that Item. As on vMaNGOS,
  unclaimed and unwon loot disappears and an encounter in progress resets.
- The killing blow records honor, durability loss and death, even for a Priest who becomes a Spirit
  of Redemption (§6), as in vMaNGOS `Unit::Kill`.
- A planned stop saves every online Character. Logout runs at the next Shard Start. Only a crash
  can return a Character to an older save. The default save interval fell from 15 minutes to one
  minute (§4). A restart and its downtime never count against a player as an ordinary logout (§6).
- A kill award in transit is lost if the receiving Shard restarts before it arrives (§7).
- The Host opens every Shard before it serves players (§3). The target for the extra restart time
  on a full world is at most 60 seconds. This target was not measured.

## 1. Declaring a Volatile Table

A table is volatile when its stored name is `volatile_` and its accessor:

```rust
#[table(accessor = game_creature_tick_cursor, name = "volatile_game_creature_tick_cursor")]
```

SpacetimeDB persists the stored name in `st_table`. Creating, republishing, replaying and restoring
a table all read that name, so they classify it alike and no list on the Host can disagree with the
data. Module code, SQL and subscription queries use the accessor. **Subscription updates carry the
stored name**, so making a subscribed table volatile also changes the names that
`native-host/src/feed.rs` and `RowTypes` in `lyracore-test-support` match.

**The compiled schema decides which tables are volatile, and the Module must agree.** Rust source
has more ways to give a table that name than a scan can follow: a `cfg_attr`, a raw string, or no
`name` at all, because SpacetimeDB then stores the table under its accessor. So no scan of the
source decides. The Host takes the stored names from the schema of the Module it is about to run and
gives the volatile ones to that Module, which compares them with `VOLATILE` in
`module/src/restart_tables.rs`. A unit test compares the plain declarations with that list, so an
ordinary mistake fails before a publish. Unless the two are equal, the Module refuses and names each
table that only one of them has. This happens three times:

| When | What a refusal leaves |
| --- | --- |
| The first publish, in the temporary database in which SpacetimeDB tries a new Module (`native_shard_start`) | No database |
| A republish, before the migration (`native_shard_publish`) | The database and the running Module as they were |
| Each time the Host opens the database (`native_shard_start`) | A closed Shard (§3) |

Each time, the Host also requires both reducers of a Module that has a Volatile Table, public and
with the list as their one argument, and `native_shard_stop` (§4) with none. A Module published
without `native_shard_start` could not be opened again. The reducers accept only a call that carries
the database identity and no connection, because a publisher can create a database under their own
identity. `native_shard_publish` runs before the migration and could commit a write, so it neither
reads nor writes a table.

The table behind a view is never volatile, nor is a table of a mounted submodule, whose stored name
has a namespace.

A Package table cannot set a `name` today. When a Package first needs a Volatile Table, the build
accepts exactly `volatile_<accessor>` from it and adds it to the list, and Package Teardown empties
the table by its accessor.

## 2. What the Host does with one

[`volatile-tables.patch`](../../native-host/volatile-tables.patch) extends what SpacetimeDB 2.14
already does for the tables behind views.

| Event | Effect on a Volatile Table |
| --- | --- |
| Commit | Memory, indexes and subscriptions as for any table. The log gets only the durable rows of the transaction. A transaction that changes no durable row writes nothing and takes no log offset |
| Snapshot | The definition is kept, the rows are not, and neither are large values that only they refer to |
| Replay or restore | The table exists and is empty |
| Development reload, republish of a WASM Module | The rows stay, because the Host process keeps running. A changed column migrates them as in any table |
| Republish of native rules | The old rules save, and the new ones start with empty tables, as at a restart (§4) |
| Rollback | As for any table |
| A table changes between durable and volatile | One table is removed and another added. The publish aborts if the old one holds rows, and rows from old history cannot return in the new one. The Host refuses to rename a table across the prefix |

An `auto_inc` sequence stays durable, so a restart does not reuse an id.
[`volatile-sequences.patch`](../../native-host/volatile-sequences.patch) reserves IDs for a Volatile
Table's `u64` sequence up to the next multiple of 4,096. The first allocation in the block writes
that exclusive end to `st_sequence` in the same transaction as the other changes. A rollback drops
the transaction's cursor and any new reservation. After a restart, either Host resumes at the stored
end. A schema change also discards unused IDs. An ID can have gaps, as before.

The log also keeps the name
and arguments of each reducer call that changed a durable row, so volatile data passed as an
argument still reaches it.

Upstream SpacetimeDB, which the durable suites run, treats the table as durable and never calls
Shard Start. Their Module build (`conformance_test_fixture`) starts its Shard at the end of `init`
instead. A test can also call `debug_start_shard`, which starts the Shard again on the rows it has.
Only the Operator may, and it exists only in builds with `debug_reducers`.

## 3. Shard Start

The Host calls the reducer `native_shard_start` as the database itself, each time it opens the
database: after `init` for a new one, after replay for an existing one, and after a Module panic
makes it open the database again. A new database is started once more before that, in the temporary
database of §1. On a republish the Host calls it for native rules (§4), and for a WASM Module only to open
a Shard whose start failed.
The order is replay, Shard Start, `client_disconnected` for stale connections, schedules, then clients.
On a split Realm each Shard starts by itself. The reducer refuses every other caller, the Operator too.

- **One call is one transaction.** An interrupted start leaves the database as replay left it, so
  the next start begins from the same rows. A crash after the commit repeats the start on its
  result, so each durable write in it must do nothing the second time.
- **It can run on an open database.** It reads durable rows only, and it empties every Volatile Table
  before it fills one. Replay leaves them empty, but a publish that repairs a failed start finds what
  that start committed.
- **If it fails, the Shard is closed and the Host stays up.** The Host logs what failed. It does not
  try again, neither for a connection nor for a call, because the same Module would fail on the same
  rows. The game ports refuse everyone. The closed Shard refuses every reducer call and all SQL,
  because SQL connects through the Module. HTTP stays open, so an Operator can read its log, see that
  the Host is healthy, and publish. A publish is the way out: it replaces the Module, runs the whole
  start of the new one, and the game ports admit players.
- **The start alone settles the world, not the disconnects after it.** SpacetimeDB then calls
  `client_disconnected` for each connection of the last run. If that fails, SpacetimeDB rolls it back,
  drops the connection and goes on, and the Host does not hear of it. So a disconnect after a start
  must find nothing to do and write nothing.
- **A Shard that has not started says so.** That happens on a Host without
  `volatile-tables.patch`, and after a republish over a Module that had no Volatile Tables.
  `shard_start::require_started` is the one test for it: the row of the first tick, which only the
  start inserts. `debug_repair_after_publish` fails with its error instead of arming schedules. The
  creature pass fails with it once a minute and skips the firings between, because the Host logs
  each failure.

It does the following, in this order:

1. Empty every Volatile Table, so no later step can read what a restart of the Host would have lost,
   and insert the first tick.
2. End the play time of every Account and every Handoff. The World Sessions are gone with their rows,
   so a Realm Shard marks every Character in its Groups and Guilds offline.
3. Settle the loot, the Auras of creatures and the duels (§7).
4. End every battleground, and then the stay of every Character that was in the world and is not held
   by a Transfer (§6). Transfers and Peer Calls keep their own durable retries
   ([ADR 0010](./0010-peer-call-channel.md)).
5. Delete the GameObjects that a spell or a script summoned, and release each open chest as its
   looter would.
6. Unload every Instance (§5), and bring the encounters in progress back to not started.
7. Run the Game Event calendar, which decides which creatures and GameObjects show.
8. Place the creatures of the open world (§5).
9. Start what else counts from a restart: the Realm list and its statistics, the ticket queue, the
   ranks of Guilds, the absence of Group leaders, mail in transit, raid resets and world PvP. Until
   stage 3 the reducer `native_vendor_stock_runtime` did a part of this when the first player connected.
10. Call the Package hook `on_shard_start`, where a Package settles its own references.

**`init` writes no live state.** It writes the spawn rows of its creatures, and Shard Start places
them like any other. The rest of `init` writes world data, settings, the seeded Character, who is
offline, and the rows of repeating schedules, all of which stay durable. What a seed writes to a
Volatile Table does not outlast the first start.

### Its budgets

- **Fuel.** SpacetimeDB limits a reducer call by fuel, not by time: 120 billion units
  (`FunctionBudget::DEFAULT_BUDGET`). It calls that "roughly 1 minute", but the time a call takes
  depends on what it does and on the machine. If the start uses more than half of it on the full
  world, the Host gives this one reducer more; `EnergyMonitor::reducer_budget` receives the name of
  the function. The start is not split into steps: a world that is half built needs a cursor, and
  every reader of the world would need to know about it.
- **Admission.** What waits for a Shard that opens gives up sooner than a start may take: the native
  feed and a connecting player after 10 seconds, any other caller after 5 to 10 for the Host's lock.
  So the Host does not wait for a first use. It opens every Shard when the process starts, side by
  side ([`open-shards.patch`](../../native-host/open-shards.patch)). It binds its game ports at once
  and accepts from them when it has tried all Shards, so an early player waits in the socket's queue.
- **The door.** From then on the ports stay bound, and the Host decides for each new connection. If a
  Shard is closed, it closes the connection at once. If a publish holds one, the connection waits for
  it once, for at most 5 seconds, and then the Host decides again. It also decides again when the
  client proves its password and when it enters the world with a Character, because a connection can
  stay open before each. So nobody enters a Realm of which a part is missing, and no state that the
  Host keeps about its Shards can be out of date. Players who are already in the world stay, and so
  does one whom a Transfer moves. A Module that panicked is gone, and the first refusal makes the
  Host open its Shard again. An HTTP call while a Shard
  opens can still fail with "unable to lock database".
- **Memory.** The transaction holds the whole new world until it commits, and WebAssembly memory
  that the start grows stays allocated. It reads spawns one by one instead of collecting them.
- **What the Host logs.** For each start that commits: the time in the reducer and the time with the
  commit, the fuel and its budget, the Wasm memory before and after, and the resident memory of the
  process and its peak. For one that fails, the reason. When it has tried all Shards, one line for
  each game port with the time since the process began, or the names of the Shards that are closed.

## 4. Shard Stop

**A planned stop is a crash directly after a save of everybody.** `lyracore stop` sends SIGTERM. On
that signal and on SIGINT the Host

1. closes its game ports and reads no further packet from the players it has. Their connections stay
   open until the process ends, because losing one logs its Character out;
2. calls the reducer `native_shard_stop` on every open Shard, again as the database itself. It saves
   every Character in the world in one transaction, the link-dead and those without a World Session
   too;
3. waits until the log on disk of each Shard holds that save, and exits.

All of it has 10 seconds, inside the 15 that `lyracore stop` waits. The Shards stop side by side, and
each has 9.5 of them. If one takes longer or fails, the Host logs its name and the reason and exits
with status 1, and its Characters return to their last save. A thread that does nothing else ends the
process after 10 seconds, so nothing that hangs can delay that. No save waits for the Host's log,
which can block. A later signal changes nothing.

`lyracore stop` cannot read that status, because it did not start the Host. So a file `unsaved` lies
in the data directory while the Host runs, and only a stop that saved every Shard removes it. If the
file is there when the process is gone, `lyracore stop` says that Characters can return to their last
save, and fails.

**What commits after the save must be no worse than a crash straight after the save.** What a player
owns is durable in the transaction that changes it (§6), so a late commit can cost position, health
and power at most.

- **The save is the last thing that runs on a Shard.** The thread that runs its reducers does not
  come back from the stop, so what waited behind it (a packet, a schedule, a call over HTTP or from
  another Shard) never runs. One case remains: a call that had already chosen the Module which a
  republish or reload then replaced can still run on the old one.
- **The Host does not close the databases.** Two tasks commit outside that thread: the delivery of
  Peer Calls and the cleanup of views. They write only system tables of SpacetimeDB, which a crash
  leaves in the same state. But a commit to a closed database ends the process at once, perhaps
  before another Shard has saved.
- **A Shard that is still opening is left alone,** because no player has reached it. It fails before
  its schedules and Peer Calls begin. A publish or reload that is running finishes first, and none
  begins after the signal.
- **On a split Realm each Shard stops by itself.** A Transfer or a Peer Call between two of them goes
  on from its durable rows after the restart, as after a crash.
- **The saved position is the one the Module has.** For a Character that only runs straight on, it
  trails the client as [ADR 0006](./0006-relay-motion-in-the-native-host.md) decision 5 says.
- **It costs one row per Character,** and a few more for one with a pet or a seat on a Transport.
  500 Characters are 500 updates of `game_character`, about a quarter of a megabyte of log. An index
  finds the players in the world, so neither creatures nor Characters that are offline add to the
  cost.

The stop does not log anyone out, although vMaNGOS does (`World::Shutdown`). The next Shard Start
has to do that from durable rows after a crash in any case, so a logout at the stop would be a
second path with the same purpose, slower, and with a different result for Deserter, downtime and a
player who lies dead. With one path, every restart tests what a crash needs.

**A publish of native rules is a Shard Stop of the old rules and a Shard Start of the new ones.** Native
rules keep their Volatile Tables in their own memory, so these rows end with them. The Host builds the new
rules and calls their `native_shard_publish` while the old ones still play. Then it

1. calls `native_shard_stop` on the old rules as their last work, and waits for the log on disk;
2. holds their thread, so that no call changes a row between the save and the migration;
3. migrates, drops the old rules, and starts the new ones.

- **If the save fails, the Host refuses the publish,** and the old rules go on. So they do if the migration
  refuses, because until step 3 the publish has only saved. Rules whose save always fails cannot be replaced
  while they run: stop the Realm and give its Shards the new rules with `spacetimedb-standalone convert`.
- **If the save panics, the publish goes on.** A panic ends the old rules with all that they held, so its
  Characters return to their last save, as after any panic. The Host logs that. A refusal would keep a repair
  of that panic out of the Shard.
- **If the new rules do not start,** the Shard is closed with the save on disk. A publish of rules that fit
  its tables opens it again. The old rules no longer fit if the migration changed one of their tables, because
  no publish takes back a column or an index.
- **The save has no limit of its own.** It is one call of the old rules, so the watchdog kills a Host whose
  save hangs, as for every other call.
- **On a split Realm each Shard does this at its own publish.**

A Development reload carries the rows over instead, and saves nothing.

**The periodic save (`native/save.rs`) becomes the bound on what a crash costs**, and it covers only
position, health and power, because stage 2 makes the rest durable as it changes. Its default is one
minute, where vMaNGOS has 15. A save logs the old and new `game_character` row, together about half
a kilobyte, so 500 players cost about 4 kB/s, beside the 780 kB/s that leave the log. The first save
of a World Session still falls at a random point between half an interval and one and a half. An
Operator can still set `PlayerSave.Interval`; with 0, a crash returns a Character to its last change
of money, XP or level.

## 5. Creatures

- **A spawn whose creature was alive** gets a living creature if the checks in `lifecycle::respawn`
  allow it (disabled spawn, Game Event, population, Instance map, encounter). The start does not
  write its row. It leaves `life_seq` alone, because no row that holds a life survives (§7). A
  population keeps its durable selection.
- **A spawn whose creature was dead** stays empty until its respawn time. If that has passed, the
  first respawn pass after the start brings the creature back. If the corpse was still lying, the
  start ends it as the decay pass does: the place of a pool member is rolled again, and what the
  corpse held is settled (§6). Since stage 2 a script that removes a corpse ends it the same way.
  vMaNGOS rolls the place when the respawn is due (`Creature.cpp:882`), so how the corpse went makes
  no difference there either.
- **A spawn that waits for a linked creature** stays due and appears in the ordinary respawn pass.
- **Summoned units** do not return. An encounter's waves have spawn rows of their own
  (`game_encounter_spawn`), and the start deletes those with the encounter.
- **No Instance is loaded.** The start unloads each run as the reaper unloads an empty saved raid
  (`instance::unload_all`), and the next Character to enter loads it again, through the portal, by a
  summon or by a login inside it. vMaNGOS has no map loaded after a restart either, and a start does
  not pay for runs that nobody returns to. `game_unloaded_run` keeps the respawn times and the empty
  chests of a run until then, and its row in `game_instance` and its finished encounters stay as they
  are, so the doors behind a dead boss are open again (`dungeons::reopen`). Everything else in the
  run is as on a first visit: a chest that was looted in part is full again. A run counts as empty
  from the start on, so one that nobody enters is reaped after the usual time.

The respawn time is rolled at death and written to `game_creature_spawn.respawn_at` in the same
transaction, as vMaNGOS saves it at death (`Creature::SetDeathState`). It lived on the corpse timer
until stage 2 and moved to the spawn row only when the corpse decayed. `arm_corpse` updates that row
at death anyway, so this adds no write. A script that removes the corpse early keeps the time, because
`Creature::ForcedDespawn` gives only a living creature a new death. The respawn pass leaves a spawn
whose creature lies dead to the decay pass.

**A future `respawn_at` always means that the creature is dead or removed.** No script writes one for a
creature that goes on living. `deadmines.rs` and `shadowfang.rs` write one at most a minute ahead, to
release a patrol.

**A creature that a script removes without a time returns at a restart,** unless vMaNGOS would have
saved a time. `Creature::ForcedDespawn` and `DisappearAndDie` save one, because they kill the creature
first; `AddObjectToRemoveList`, `DeleteLater` and `RemoveFromWorld` do not. A check in
`lifecycle::respawn` can still keep it away, as for the minions of a finished encounter.

## 6. Characters

`game_character` is the only copy of a Character that a restart leaves, and it is complete since
stage 2:

- `WorldEntity::write` saves the whole Character whenever its money, XP, level, bank slots, death or
  ghost state, map, Instance, zone or rest changes, in the same transaction. It saves the whole
  Character so that the copy is always a state the player was in, never new money beside an old
  level. A teleport and a landing save the whole Character as well. An Architecture Test names every
  other function that writes one of those columns, each with its reason: the Character has no unit,
  or the departure in the same transaction saved it, or the transaction ends with the save. It reads
  one Module function at a time. It does not see a Package, or a row that a function changes and
  leaves to its caller, such as `redirect_login` or the PvP Flag in `pvp::save`.
- The save takes what only a logout used to save: the seat on a Transport, the current summon, and
  the health and Auras of a Hunter pet. The dungeon exit and the deferred graveyard stay with the
  departure, which reads them from the saved Character instead of the unit row.
- Every save stamps `saved_at_micros`, and a restart counts on from there. So whatever settles an
  interval of time for a Character ends with a save: a login, the entry of a sessionless Character, a
  logout and the rest that an inn gives every ten seconds. A new Character has a stamp from the start. The countdown of an Item only shows
  the time and settles nothing until its owner leaves.
- An Architecture Test names each `game_world_entity` column that a Character uses as owned, saved
  or derived. A new column fails it until someone decides.

Everything else that a player owns already has durable rows of its own: Items, quests, spells,
reputation, mail, guilds, `game_hunter_pet` and player corpses.

### The departure at a restart

`CharacterDeparture` has a third kind beside `Logout` and `Transfer`: `Restart`. It runs
`character::remove_loading_character`, which works without a unit row, for every Character that was
online. It differs from a logout in three ways.

- **Its time is `saved_at_micros`, not the time of the start,** or the downtime would count against
  the player: an Item that ages only in play and has ten minutes left would be gone after an hour of
  downtime, and so would every shorter buff. Items, Auras, rest, played time and
  `last_logout_micros` all take the time of the save, and temporary enchantments follow because they
  measure from `last_logout_micros`.
  - **What began after the save starts anew.** An Aura and a temporary enchantment get back at most
    their full duration. An Item is charged up to the save or up to its own last measurement,
    whichever is later. A split measures the new stack and leaves the old one alone, so after a
    restart the halves of a stack that was split since the save can differ, by at most the time
    between two saves. We leave that: neither half has less than it had when the Shard went down, and
    a common measurement would need a write for every timed Item at each save.
  - **Timed quests do not follow by themselves.** Their deadline runs in real time while the
    Character is offline, as on vMaNGOS, so a quest with ten seconds left would be overdue after any
    downtime. The departure moves each deadline: the quest has the time left at the start that it had
    at the save, in whole seconds as after a logout. A Character is saved when it accepts one. From
    the start on it runs again. The quests of a Character that had logged out before the Shard went
    down keep their deadlines, because nothing records when that was.
- **It is not desertion.** `battleground::logged_out` marks a Deserter even without a unit row, so
  the start ends each battleground before the Characters depart. A Character returns to where it
  queued. One that was dead there is alive, as it would be if it had left. Places in a queue stay for
  a minute, as after a lost connection.
- **It does not release the spirit of the dead.** They lie where they died, and a Soulstone or
  Reincarnation that they could use at that moment is still theirs. What was left of the six minutes
  until the release runs on from their login, or the release would come before they could choose.

Conjured Items vanish after 15 minutes offline. For that rule, a logout before the last Shard Start
counts as a logout at that start. The play time limit counts up to the last save. What runs in real
time on vMaNGOS keeps running through a restart: auctions, mail, raid resets, spell cooldowns, and
Items whose template says real time.

**A World Port goes on.** The saved Character is already at its destination, as in vMaNGOS
(`Player.cpp:16408`), and the next login takes it there, with a Transfer if another Shard holds the
map. A lost connection returns such a Character to where it left, but that place is known only to the
World Session, which a restart ends. A Character that is too large for the Transfer goes home or to a
graveyard on its own Shard.

Whatever a login restores, a restart restores: a Hunter pet that was out, as the last save has it, a
flight whose fare is paid, a saved seat on a ship. A sessionless Character is never online. The start
takes one that a Package controls as present unless it has left since it last entered through
`actor::restore_sessionless_body`. It departs like the others,
and `actor::restore_sessionless_body` resumes its Auras, Items, enchantments, timed quests and rest.
Its Package calls that from `on_shard_start` or later.

A Character that a Transfer has delivered and that has not entered the World Shard yet has already
departed from the other one. Its Items stand still, but its buffs and timed quests run through the
downtime. That lasts as long as the loading screen.

**The dead stay dead.** A death writes `game_character_death`, and a login restores the body from
it, so a Character that had not released its spirit lies where it died. That holds for a Priest with
Spirit of Redemption too. Honor, durability loss and that row used to wait on the unit until the
spirit form ended, and a crash would have dropped all three. In vMaNGOS `Unit::Kill` settles them at
the killing blow (`Unit.cpp:1100`, `1180`, `1199`), and only the body waits; stage 2 does the same.
The corpse reclaim streak and the release after six minutes are written at the blow too. They count
from the end of the spirit form, where `Player::KillPlayer` starts them, and that end writes neither.
The departure removes the Aura of the spirit form (27827) from a Priest it leaves dead, as the end of
the form does.

### Rewards that are owed

- **A quest reward that comes later.** A turn-in marks the quest rewarded and casts its spell on the
  Character, often with a cast time. If the player left first, only a spell that teaches was repeated
  at login (`recover_reward_spells`), and any other reward was lost. Since stage 2 the turn-in also
  inserts a row in the Character-owned table `game_quest_reward_spell`, and world entry casts what is
  still there. **The accepted cast is the delivery** (`reward_spell::cast`): the spells, skill,
  reputation, honor and Items that it gives and the end of the debt are one transaction. An Item that
  does not fit whole goes by mail in that transaction instead. A buff or a teleport that comes to
  nothing after the cast is not owed, because it is no lasting possession.

  That is enough because no reward spell of the World Source gives something to keep in any other way:
  of 114, 56 only teach, 8 give honor, 7 reputation and one an Item, and the one projectile and the
  three Auras that cast a second spell carry a buff and teleports. The import reports a quest whose
  reward breaks this by an effect, a spell that it casts or a script of either
  (`quests.reward-spell-pays-late`). It does not see what the Module does for a dummy, so a reward
  that is one has to be read there. Of five, one gives something to keep: Arcane Cloaking (28006)
  attunes to Naxxramas. vMaNGOS does that with an Aura after two seconds, and we do it with the cast.
- **A won Item.** `settle_roll_grant` leaves the Item on the corpse, reserved for the winner, if the
  winner has full bags after Need or is out of the world. `award_single_roller` does the same. Since
  stage 2 that row is marked as won, and `clear_drops`, which every removal of loot goes through,
  mails each won Item before it deletes the row. That covers the ordinary decay, which used to lose
  the Item, and the restart, where the start ends each corpse as the decay does. The letter comes
  from the creature, and a win of more than one stack comes in a letter for each stack. A Character
  that is deleted leaves what it had won to the other looters. On a chest a won Item needs nothing,
  because the chest and its loot are durable.
- **An open Loot Roll** has decided nothing. It ends without a winner at a restart, because those who
  had not answered yet would lose their chance.

Everything else we found is paid in the transaction that decides it. Stage 3 checks each scheduled
table that becomes volatile for another debt to a player.

## 7. Rows that refer to something volatile

One question decides each table. **Would a player lose something they own or have earned, or an
Operator a setting or a record, if this row vanished?**

- Yes: the table is **durable**.
- No, and each row names a unit, a World Session, a cast, a fight or a script step: it is
  **volatile**. Every table with a creature's `life` in it is one, scheduled or not.
- No for some rows and yes for others: it is **mixed**. It stays durable, and the start deletes the
  rows that must not survive.

| Reference | Rule |
| --- | --- |
| Corpse timers, taps, kill groups, damage records, threat, AI state, movement | Volatile |
| Kill credit, XP, reputation, quest progress | Durable, written by the transaction of the death. Nothing is owed to a corpse afterwards |
| Kill credit for a Character on another Shard | Earned when its own Shard writes it. The Peer Call names a World Session, and `at_holder` refuses it for a later one, so that nobody is paid for a kill from before they logged in. One Host runs every Shard, so only an award in flight at the restart is lost |
| Loot (`game_corpse_loot` and its eligibility and quest slots) | Mixed. The start mails won Items (§6) and deletes the rows of creature corpses. Loot of an opened Item, or of a chest in the open world, stays, or a restart would refill it |
| Loot Rolls and their votes | Volatile. The start releases an Item that was rolled for on a chest; one on a creature corpse goes with it |
| Player corpses, spirit release and resurrection timers | Durable |
| Charm, possession, control, guardians, totems, summons | Ended |
| Auras, spell cooldowns | Mixed. Those of Characters are durable, the rest are deleted |
| Global cooldowns, school locks | Volatile, for Characters too. A logout deletes them |
| Instances, saves, lockouts, encounter states | Durable, but the creatures and objects of a run are unloaded (§5). An encounter in progress becomes not started; a finished one stays finished |
| Battlegrounds | Ended without a winner and without Deserters. A place in a queue is durable and lasts a minute after the start, also that of a Character on another Shard |
| Invitations to a Group or a Guild | Volatile. If the answer is still on its way to the Realm Shard at the restart, it is lost too |
| GameObjects | Durable with their timers in the open world, as on vMaNGOS. The start deletes those that a unit, a spell or a script put there |
| Schedules that name a unit, cast, fight or World Session | Volatile |
| Schedules for auctions, mail, Item expiry, honor, raid resets, Game Events, Transfers and Peer Calls | Durable |
| World Sessions, AOI Grants, Motion Permits, delivery | Volatile. One Host runs every Shard, so a Realm Shard ends its record of all World Sessions at its own start (§3). If only a World Shard starts again, after a Module panic, the Realm Shard keeps the World Sessions that this Shard held until each Account logs in again. If that Shard runs the Battleground Queues, Characters on other Shards lose their places after a minute |

`module/src/restart_tables.rs` names every table of Core and what the start does with it. A test fails
for a table that it does not name.

It names no Package table. The start neither empties nor writes one, because Core cannot know what it
holds. A Package that keeps state about a unit, a cast or a World Session settles it in its own
`on_shard_start` (§3), and its own tests have to find a reference that it forgot. A Package table
becomes volatile as a Core table does, by its stored name (§1).

## 8. Stages

Each stage leaves a Realm that is safe to run. Each is one PR, except stage 2, which is two.

1. **The capability.** The Host patch, Shard Start, and `game_creature_tick_cursor` as the one
   Volatile Table. The native check `volatile-tables` proves commit, subscription, log, snapshot,
   kill, SIGTERM, recovery from the older snapshot, and republish.
2. **What a restart must keep is durable.** The world still comes back from its durable tables, so
   either half can ship first.
   - *Owned and owed* (§5, §6): the complete save, the respawn time at death, the settled death of a
     Priest, the reward spells and the mailed Items. The native check `crash` kills the Host at
     random moments while Characters loot, trade, level, learn, turn in quests and buy, with reward
     spells still to be cast and with corpses that go while they hold a won Item. It reads the last
     committed state from the commit log. After the start, and again after the login, each Character
     must have exactly what it owned and was owed then, no less and no more, and in the end every
     won Item must have come by mail. One more kill leaves rewards that the bags have no room for.
   - *Shard Stop* (§4) and the save every minute. The native check `shard-stop` stops the Host with
     SIGTERM and with SIGINT while Characters move and fight, and finds each at its last position,
     health and power. In `split-shard-stop` one Shard hangs and one fails. The third has saved, and
     the process ends after 10 seconds.
3. **Shard Start rebuilds the world** (§3 to §7) while its tables are still durable. This is where
   gameplay can break.
   - Checks cover a first start, a kill in each state of §7, a kill during the start, and an hour of
     downtime against an Item, a buff and a timed quest.
   - The spawn path loads terrain and equipment, runs scripts and calls Package hooks. The check
     decodes the log of the start: it may write only the durable tables that §3 to §7 name, and a
     second start on its result writes nothing but its own time.
   - On the full world it measures wall time, fuel, peak memory of the process and of the Module,
     and the time until the first player is in, on a Realm with one Shard and on a split one.
4. **The tables become volatile, all in one PR:** `game_world_entity`, the `CLEARED` list of the
   creature teardown test in `crates/lyracore-source-scan/src/tripwires.rs` except the mixed tables, and every other
   volatile table of §7. Together, because a creature returns under its old guid, and a durable row
   left from its last life would attach to it. The PR changes names only: stage 3 already emptied the
   same tables at each start. The log rate is measured on the full world; the target is a cut of 85%
   or more.
5. **Auras of creatures, only if stage 4 misses the target.** They are about half of what is left
   in the log. A Volatile Table for creatures beside the durable one for Characters would double
   every reader, so it needs the measurement first.

## 9. Other records

- [ADR 0006](./0006-relay-motion-in-the-native-host.md) decision 5 said that a crash loses at most
  the motion since the last sample. It now loses the motion since the last save.
- [ADR 0012](./0012-narrow-unit-rows.md) stands on tick cost only. Its byte counts no longer argue
  for narrow rows, and they describe a row of 91 columns that now has 126. The pose table it holds
  back needs a new benchmark of tick time.
- [ADR 0011](./0011-load-world-data-through-one-row-loader.md) is unaffected. World data is durable.

## Rejected

- **A list of volatile tables on the Host.** The Host would have to persist it for each database,
  version it and keep it equal to the Module's. A stored name does that in one place.
- **An attribute in SpacetimeDB's table definition.** It is the better home, but it changes the
  bindings, the Module definition format and the system tables, all of which we would then carry.
- **Narrower rows alone.** The pose table of ADR 0012 would leave 612 to 680 kB/s, and a wider one
  286 to 308 kB/s. Either turns many unit reads into two.
- **A second database or in-process memory for creatures.** Combat reads and writes creatures and
  Characters in one transaction, with rollback. ADR 0006 rejected it for the same reason.
- **Rerolling the respawn time of a creature whose corpse was lying.** It needs no write at death,
  but a restart would then move the respawn of a world boss.
- **A clock row that the Shard writes as it runs,** to know when it went down. The time of the last
  save needs no extra write, and it belongs to the same moment as the rest of the saved Character.
- **Placing creatures in batches after players are admitted.** Quests, linked spawns and encounters
  would run against a world with holes in it. The respawn pass would also need about five minutes.

## Evidence

A decoder read the commit log of the alpha.6 Realm (full world, 50,649 living creatures) on
2026-12-22, for 56 seconds while it was quiet and for 60 seconds during the economy walk test.

| | Quiet | Walk |
| --- | ---: | ---: |
| Log | 881.6 kB/s | 903.7 kB/s |
| Log with units, movement splines and patrols volatile (projected) | 98.5 kB/s | 131.8 kB/s |
| Cut | 88.8% | 85.4% |
| Time to fill a log segment | 20 min, then 182 min | 20 min, then 136 min |

vMaNGOS is cited at `d9173eca3ea08dd985c52dabbcc826898d1d0b77`. In the quiet window units were 79.5%
of the log, splines 8.3% and Auras 5.4%. A snapshot shrinks by about 2%, because imported world data
fills it; the gain is that there are fewer. The projection claims no saving in tick time.
