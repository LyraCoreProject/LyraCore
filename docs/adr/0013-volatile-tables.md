# 0013. Keep simulation state in Volatile Tables

Proposed, 2026-12-22. Stage 1 (§7) ships with this record. [Rulings](#rulings) says who decided what.

SpacetimeDB writes every row change to the commit log, the creature simulation included. A
full-world Realm with almost nobody in it logged 0.88 MB/s on 2026-12-22, and 79% of that was
`game_world_entity`: one creature update logs 1,088 bytes, the old row and the new. That fills a
1 GiB log segment in 20 minutes, and each new segment forces a snapshot of about 2.1 GB. vMaNGOS
keeps the same state in memory. After a restart its creatures stand at their spawns.

**LyraCore writes durably only what must survive a restart.** The rest lives in Volatile Tables: the
same database, the same transactions and the same subscriptions as before, but no commit log and no
snapshot. After a restart they are empty, and the Module rebuilds the world from spawn data.

## Rulings

| Ruling | Decided by |
| --- | --- |
| Creatures restart at their spawn, alive and with no memory: position, movement, AI state, threat, combat, taps and timers are gone | Owner, 2026-12-22 |
| Realms from before 0.1 may start fresh. No migration, no upgrade in place | Owner |
| A restart never loses or duplicates what a player owns or has earned: money, Items, XP and level, quest progress and credit, mail, guild state, spells, reputation, permanent pets, player corpses. It is durable in the transaction that changes it; a periodic save is not enough | Coordinating agent, to confirm |
| After a crash, a Character's position, health, power and Auras may be those of the last save, as on vMaNGOS | Coordinating agent, to confirm |
| A creature killed in an Instance stays dead until its respawn or the reset. Open-world respawn times are not kept, which vMaNGOS does keep | Coordinating agent, to confirm |
| Loot left on a creature corpse is lost, as on vMaNGOS. An encounter in progress resets | Coordinating agent, to confirm |
| On the full world, Shard Start adds at most 60 seconds to a restart | Coordinating agent, to confirm; not measured |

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

An Architecture Test refuses any other stored name. A Package table cannot set one today
(`module/build.rs`). When a Package first needs a Volatile Table, the build accepts exactly
`volatile_<accessor>` from it, and Package Teardown empties the table by its accessor.

## 2. What the Host does with one

[`volatile-tables.patch`](../../native-host/volatile-tables.patch) extends what SpacetimeDB 2.14
already does for the tables behind views.

| Event | Effect on a Volatile Table |
| --- | --- |
| Commit | Memory, indexes and subscriptions as for any table. The log gets only the durable rows of the transaction. A transaction that changes no durable row writes nothing and takes no log offset |
| Snapshot | The definition is kept, the rows are not, and neither are large values that only they refer to |
| Replay or restore | The table exists and is empty |
| Republish, Development reload | The rows stay, because the Host process keeps running. A changed column migrates them as in any table |
| Rollback | As for any table |
| A table changes between durable and volatile | One table is removed and another added. The publish aborts if the old one holds rows, and rows from old history cannot return in the new one |

An `auto_inc` sequence stays durable, so a restart does not reuse an id. The log also keeps the name
and arguments of each reducer call that changed a durable row, so volatile data passed as an
argument still reaches it.

Upstream SpacetimeDB, which the durable suites run, treats the table as durable and never calls
Shard Start. From stage 3 those suites start a Shard with a debug reducer that the Operator may call.

## 3. Shard Start

The Host calls the reducer `native_shard_start` as the database itself, each time it opens the
database: after `init` for a new one, after replay for an existing one, and after a Module panic
makes it open the database again. It does not call it on a republish. The order is replay, Shard
Start, `client_disconnected` for stale connections, schedules, then clients. On a split Realm each
Shard starts by itself.

- **One call is one transaction.** An interrupted start leaves the database as replay left it, so
  the next start begins from the same rows. A crash after the commit repeats the start on its
  result, so each durable write in it must do nothing the second time.
- It reads durable rows only. It fails if a Volatile Table holds a row, which means that a Host
  without Volatile Tables wrote the database.
- If it fails, the Host does not open the database and no player is admitted.
- It has the Host's budget of 60 seconds a call. If stage 3 measures more than 30 seconds on the
  full world, the Host raises the budget for this call alone. It is not split into steps: a world
  that is half built needs a cursor, and every reader of the world would need to know about it.
- `VOLATILE_TABLES` in `module/src/shard_start.rs` lists every Volatile Table and says how its rows
  come back. An Architecture Test compares the list with the declarations.

From stage 3 it does the following, in this order:

1. Empty the tables that stage 4 makes volatile. In stage 4 this becomes the check above.
2. Log out every Character that is online and not held by a Transfer (§5). Transfers and Peer Calls
   keep their own durable retries ([ADR 0010](./0010-peer-call-channel.md)).
3. Settle the durable rows that named something volatile (§6).
4. Place the creatures (§4).
5. Do what `native_vendor_stock_runtime` does today. That reducer and `game_vendor_stock_runtime`
   go; `game_vendor_stock` and `game_vendor_grid_watch` become volatile.
6. Call the new Package hook `on_shard_start`, where a Package settles its own references.

## 4. Creatures

- **Open world.** Every spawn that the checks in `lifecycle::respawn` allow (Game Event, population,
  Instance map) gets a living creature, whatever its timers say. The start writes a spawn row only
  to clear an armed timer. It leaves `life_seq` alone, because no row that holds a life survives
  (§6). A population keeps its durable selection. A spawn that waits for a linked creature stays
  due and appears in the ordinary respawn pass.
- **Instances.** A copy with an armed `respawn_at` or `despawn_at` stays dead. The kill wrote that
  row, so a boss is dead in the same transaction that recorded the kill. If the corpse had not
  decayed, its exact respawn time is lost with it, and the start rolls a new one from the restart.
  Stage 3 also has to find the scripts that remove an Instance creature without arming a timer, and
  make them arm one.
- **Summoned units** have no spawn row and do not return.

## 5. Characters

**To a Character, a restart is a logout at its last save.** The start runs
`character::remove_loading_character`, which logs a Character out from `game_character` without its
unit row. Whatever a login restores, a restart restores: a Hunter pet that was out, a flight whose
fare is paid, a saved seat on a ship.

`game_character` is therefore the only copy that counts, and stage 2 makes it complete:

- `WorldEntity::write` saves the whole Character whenever its money, XP, level, bank slots or ghost
  state changes, in the same transaction. It saves the whole Character so that the copy is always a
  state the player was in, never new money beside an old level.
- What only a logout saves today (`remove_live_character`: seat on a Transport, Warlock pet, Hunter
  pet health and Auras) moves into the save. The dungeon exit and the deferred graveyard stay with
  the logout, which reads them from the saved Character instead of the unit row.
- The save every 15 minutes (`native/save.rs`, the vMaNGOS default) stays, for position, health and
  power.
- An Architecture Test names each `game_world_entity` column that a Character uses as owned, saved
  or derived. A new column fails it until someone decides.

Everything else that a player owns already has durable rows of its own: Items, quests, spells,
reputation, mail, guilds, `game_hunter_pet` and player corpses. A Character that died and had not
released its spirit logs in alive at its last save, as after a crash of vMaNGOS. A restart is not desertion: the
start ends a Character's battleground without the Deserter debuff. Sessionless Characters are logged
out as well, and their Package puts them back from `on_shard_start`.

## 6. Rows that refer to something volatile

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
| Loot (`game_corpse_loot` and its eligibility and quest slots) | Mixed. The start deletes the rows of creature corpses. Loot of a chest or an opened Item stays, or a restart would refill it |
| Loot Rolls | Ended. A chest Item goes back to the chest; one on a creature corpse goes with it |
| Player corpses, spirit release and resurrection timers | Durable |
| Charm, possession, control, guardians, totems, summons | Ended |
| Auras, cooldowns, spell locks | Mixed. Those of Characters are durable, the rest are deleted |
| Instances, saves, lockouts, encounter states | Durable. An encounter in progress becomes not started, as `blackwing_lair::restart` and `molten_core::restart` do for theirs; a finished one stays finished |
| Battlegrounds | Ended without a winner |
| GameObjects | Durable with their timers, as on vMaNGOS. The start deletes those that a vanished unit owned |
| Schedules that name a unit, cast, fight or World Session | Volatile |
| Schedules for auctions, mail, Item expiry, honor, raid resets, Game Events, Transfers and Peer Calls | Durable |
| World Sessions, AOI Grants, Motion Permits, delivery | Volatile |

## 7. Stages

Each stage is one PR and leaves a Realm that is safe to run.

1. **The capability.** The Host patch, Shard Start, and `game_creature_tick_cursor` as the one
   Volatile Table. The native check `volatile-tables` proves commit, subscription, log, snapshot,
   clean stop, kill, recovery from the older snapshot, and republish.
2. **Owned values are durable when they change** (§5). Behaviour does not change. A native check
   kills the Host at random moments while Characters loot, trade, level and buy, and compares what
   they own with the last committed state.
3. **Shard Start rebuilds the world** (§3 to §6) while its tables are still durable. This is where
   gameplay can break. Checks cover a kill in each state of §6 and a kill during the start. The
   start is measured on the full world against the 60 seconds.
4. **The tables become volatile, all in one PR:** `game_world_entity`, the `CLEARED` list of the
   creature teardown test in `module/src/tripwires.rs` except the mixed tables, and every other
   volatile table of §6. Together, because a creature returns under its old guid, and a durable row
   left from its last life would attach to it. The PR changes names and moves each table from the
   list that Shard Start empties to `VOLATILE_TABLES`. The log rate is measured on the full world;
   the target is a cut of 85% or more.
5. **Auras of creatures, only if stage 4 misses the target.** They are about half of what is left
   in the log. A Volatile Table for creatures beside the durable one for Characters would double
   every reader, so it needs the measurement first.

## 8. Other records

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

In the quiet window units were 79.5% of the log, splines 8.3% and Auras 5.4%. A snapshot shrinks by
about 2%, because imported world data fills it; the gain is that there are fewer. The projection
claims no saving in tick time.
