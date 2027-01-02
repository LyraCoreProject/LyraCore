# Danger zones

This page is the authority for the traps below and for schema migration rules. Each entry cost
real debugging time at least once. A change that breaks a rule in §1 needs a human review before
it ships, whoever wrote it.

A patch release, such as 0.1.1, must take over the Realm that an earlier release of its line made,
so each change to it follows [Changes inside a release line](#changes-inside-a-release-line). 0.2
keeps the database of a 0.1 Realm too. Its update gives the Shards native rules in place
([how](../native-host/tests/life.md#convert-a-realm-of-lyracore-01)), and that refuses the same changes as a
publish. So 0.2 may only add to the tables of 0.1, or remove a table that has no rows
([#2233](https://github.com/LyraCoreProject/LyraCore/issues/2233)). 0.3 takes over a Realm of any 0.2
release in one step ([From 0.2 to 0.3](#from-02-to-03)). A Realm from before 0.1.0 needs a new
database and an import. Then use a new database name and keep the old database intact.

The migration notes below record what each change did, and "this release" in a note means the
release that carried the change. Most notes are from before 0.1.0, when a new release needed a new
database. A note that says that a publish disconnects no client is also older than 0.2: with native rules,
every publish ends all World Sessions. Where a note says to reimport an Import Family, pass [the Realm's
`--world-profile`](data-ingestion.md#reimport-with-the-realms-profile): without it, most families
clear their rows for the whole world and load only the area around Northshire.

## 1. Do-not-touch traps

1. **`spacetime publish -c` is destructive.** It wipes the database and breaks login until
   `claim_operator` runs again. Never run it. Plain `spacetime publish` auto-migrates, or aborts
   without touching the data. `lyracore publish` refuses to forward `-c` or any other flag-shaped
   argument, so deploy through it.
2. **Migrations:**
   - A new column goes at the END of the struct with a `#[default(...)]`. That is an additive
     auto-migrate. A column anywhere else makes the publish abort.
   - SpacetimeDB SQL INSERT needs every column, and it matches values to columns by position, not by
     the names it lists. It never checks those names. Imports do not write SQL: they load through
     `load_rows` ([data ingestion](data-ingestion.md#full-source-import)), which names each column
     by its published snake_case name and takes an omitted column's published `#[default]`; the
     EventAI and relay definitions keep their packed reducers ([ADR
     0011](adr/0011-load-world-data-through-one-row-loader.md) §3). The SQL writers left are the test
     writers. `Standalone::assert_sql` and the Native Host's `host.sql` pass each statement through
     an `in_table_order` (`lyracore_shared::import_sql`, or `native-host/sql_defaults.py`), which
     writes every published column in published order, takes a missing value from the column's
     default and refuses a name the table lacks. Both `canonical` ports follow SpacetimeDB 2.14's
     convert_case 0.6 naming; recheck them when SpacetimeDB is upgraded. Any other SQL writer must
     name columns in table order. `Standalone::insert_row` fills a column with neither a value nor
     a default with its type's zero, the zero Identity included. SpacetimeDB 2.14 SQL has no literal
     for a Timestamp, an Option, an enum or a Vec other than bytes, so a fixture writes a table with
     one of those through a reducer or `load_rows`.
   - Change native reducer arguments and their Host calls together. The Host and Module also share
     the BSATN layouts of `game_native_cipher` and `game_native_packet`. Update
     `native-host/src/feed.rs` with `module/src/native/mod.rs`, then run the native protocol check.
     Both sides' unit tests pin these layouts, and `game_native_motion_permit`, to the rows in
     `native-host/src/delivery_rows.rs`. Publish a Module with `game_native_motion_permit` before
     you start a Host that reads it; that Host opens no native connection without it.

   **A defaulted column's default can be a valid value, not a sentinel (#456).** `cell` was
   END-appended to the AOI-scoped tables as `#[default(0i64)]`, and 0 is the packed id of grid cell
   (0, 0), so every existing row claimed that cell and static `game_gameobject` rows stayed
   invisible until `debug_backfill_cell_ids` restamped them. When you END-append a defaulted column
   that something indexes or filters on, ask what the default means as a value. The migration will
   apply cleanly and still be wrong.
3. **The 5875 partial-VALUES crash.** A partial `UNIT_FIELD_*` update must not carry
   `OBJECT_FIELD_TYPE`. Sending TYPE again crashes the client (null+0x110). `UpdateObject::values`
   in `crates/lyracore-protocol/src/codec/update_object.rs` checks this only in debug builds. Copy
   `build_health_values` or `build_player_resistance_values` in
   `crates/lyracore-protocol/src/codec/values.rs`; each has a wire-pinning test.
4. **`SMSG_SET_FACTION_STANDING` sends the reputation index** (`Faction.dbc` `ReputationListID`),
   not the `faction_id`. The id indexes past the client's 64-slot array and crashes the client
   with ERROR #132. It and `SMSG_INITIALIZE_FACTIONS` send the stored standing less the
   Character's base standing; the client adds the base from its own Faction.dbc.
5. **Don't gate features on client-display readback.** The server is authoritative, so verify
   effects server-side. Flag client visuals for a human to look at.
6. **`#[default(...)]` cannot default a `String` column.** The SpacetimeDB macro type-checks every
   default inside a `const` block, and dropping a `String` in const-evaluated Rust is
   `error[E0493]` on stable. This blocks `#[default(String::new())]` and `#[default("")]` alike.
   Numeric and bool defaults are fine. Put new `String` data in a new table instead: it has no
   existing rows, so no column needs a default. `game_creature_waypoint` and `game_creature_spell`
   use the same one-row-plus-child-rows shape. See `NpcTextSlot` in `module/src/gossip.rs`.
7. **Never `.iter()` or `.count()` a spatial table** (`game_world_entity`, `game_corpse`,
   `game_creature_spawn`, `game_gameobject`, `game_dynamic_object`), including through the usual
   `let entities = ctx.db.game_world_entity();` handle. Use `helpers::entities_near` for a radius
   search and `helpers::in_same_partition` for a membership test. A whole-table scan costs O(world)
   and ignores the map and Instance partition that gameplay depends on.
   `partition_discipline_tripwire` in `crates/lyracore-source-scan/src/tripwires.rs` enforces this with a per-file
   budget that only shrinks. Raise a budget only for a realm-wide or partition-managing read, with
   a one-line reason.
8. **Never `.iter()` or `.count()` `game_character_quest` at runtime.** It holds every
   Character's rewarded history, so a whole-table scan costs the age of the Realm. Read one
   Character's log through `by_character_active`. `partition_discipline_tripwire` enforces this
   too: its `CHARACTER_QUEST_WHITELIST` is empty, and only a startup, Operator or repair site may
   join it, with its reason.

### Changes inside a release line

A [Release Line](../CONTEXT.md#releases) is the releases that share the first two version numbers.
Any release of a line must take over a Realm that any earlier release of the line made, with no
release or Operator step in between: an Operator can go from 0.1.0 to 0.1.3 and never run 0.1.1.
A review refuses a change that breaks one of these rules.

- **Schema.** A patch adds tables, and END-appended columns with a default (traps 2 and 6). It
  removes or renames no table or column, moves or retypes no column, and makes no existing table
  volatile. A table that a patch retires stays declared, `debug_repair_after_publish` empties it,
  and the next line drops it ([Removing a table](#removing-a-table)). In the 0.1 line, a
  patch adds a [Volatile Table](#volatile-tables) only if the Module works while the table is empty,
  because an update to a 0.1 release does not run the Shard Start after the publish.
- **Encoded values.** Some columns hold bytes that the rules encode from a Rust type, such as
  `game_item_aura.definition`. No publish and no schema test sees a change of that type. A patch that changes
  it must still read the bytes that every earlier release of the line wrote, or write the new ones to a new
  column.
- **Data.** Every transform of existing rows is in `debug_repair_after_publish`. `lyracore start`
  and `lyracore dev up` call it at each start, so a second run of a transform must change nothing.
- **Native Host.** It opens the data directory of every earlier release of the line. With the
  earlier Module it gets far enough for the publish to replace that Module, and then the Realm
  serves play without a second start. A change of the disk format or of the SpacetimeDB version
  waits for the next line.
- **World data.** The new Module is correct on rows that the first importer of the line wrote, with
  each new column at its default. No patch needs a reimport. A fix that takes effect only after a
  reimport names its Import Family in the release notes, and the Operator chooses whether to import.
- **Project folder and Packages.** The CLI reads the state that an earlier release of the line
  wrote in `.lyracore/`. The Package API version stays.

Any change that breaks a rule above goes to the next line, with a line for the migration guide of
that line.

### From 0.2 to 0.3

0.3 takes over a Realm of any 0.2 release in one step. The Operator does not have to run the last 0.2 release
first. So 0.3 reads everything that any 0.2 release stored, and the rules above decide what that can be. The
two Realms that [the release steps](releasing.md#keep-played-realms) keep are its test input.

0.3 may change what 0.2 stored. Its update does that while the Realm is stopped, and it raises the [Format
Number](#the-realm-record) before the first change.

### The Realm Record

`realm.json` in the data directory of the Host says which Releases made the data. In a project folder that is
`.lyracore/native-data/realm.json`:

```json
{
  "format": 1,
  "created_by": "0.2.0",
  "updated_by": "0.2.1"
}
```

- `created_by` is the Release that created the Realm, and it never changes. `0.1` is a Realm that came from
  0.1, whose releases did not record their version.
- `updated_by` is the last Release that started the Realm or gave it new rules.
- `format` is the Format Number, the version of everything in the data directory.

A Custom Release has its full version there, such as `0.2.0+myname`. The Host reads the version from the
`release.json` of its Release. A Host from a Source Checkout, or one copied out of its Release, has none and
writes `source`.

The Host writes the file (`native-host/src/realm_record.rs`). It does so at a start, before a Shard opens, and
in `convert`, before the first Shard changes. A start of the same Release writes nothing, and neither does a
live reload. There is one file for all Shards. Every copy of the data directory includes it, so a failed
update also puts the old record back.

**An earlier Release refuses later data.** The Host reads the record before it opens anything else. If the
Format Number is higher than its own, `start` and `convert` change no file and name both versions. `start`
ends with status 78, so the watchdog does not try again. The later Release still opens the Realm.

**Raise `FORMAT` in the Release that first stores something that an earlier Release would misread.** Examples
are another disk format and a new meaning of a stored value. A new table or column needs no higher number,
because the publish of the earlier rules refuses to drop a column, or a [table that has
rows](#removing-a-table).

A published Host cannot change, and 0.2.0 already looks for this file. So these rules hold for every later
Release:

- The file keeps its name and its three fields. More fields are allowed.
- The Release writes the higher number before it changes anything else in the data. Then an earlier Release also
  refuses what an interrupted update leaves.
- The number never goes down. To go back, restore a copy of the data from before the update.

### Changing the World Source

A classic-db to vmangos re-import replaces world content and changes spawn guids. Rebuild Package
Spatial Claims against the new Import Revision and recreate Instances. Classic-only quest, item
and credit ids can disappear while Character records still refer to them. Follow
[the source migration procedure](native-operations.md#move-an-existing-realm-from-classic-db-to-vmangos),
including a restored-copy rehearsal and the order of world import before Package apply.

### After every publish

Call `debug_repair_after_publish` as the Operator on each Shard. `init` does not run again on an
auto-migrating publish, so this reducer arms the interval schedules `init` arms
(`arm_interval_schedules` in `module/src/seed.rs`), re-seeds the curated content and fixtures, and
runs the repairs the migration notes below name; `debug_repair_after_publish` in
`module/src/operations.rs` lists them. A skipped call looks like a mid-session hang, not an error.
On a Shard that has not started it changes nothing and fails with "this Shard has not started"; see
[Volatile Tables](#volatile-tables).
`lyracore start` and `lyracore dev up` call it on the Shard `lyracore`, and `lyracore import` on each
Shard that it fills. `./lyracore publish` and `lyracore packages apply` call it on each Shard that they
publish to.

Its chest step stamps a respawn time only on a chest whose template has `respawn_secs` above 0. An
imported chest has none until the `gameobjects` Import Family is reimported with the current
importer; that reimport also resets every chest to closed and clears every picked lock.

Its summoned-copy step links an Instance copy made before `game_gameobject_copy` existed to the
summoned spawn at its place and hides it. It finds nothing until the `gameobjects` reimport names
the summoned spawns; `lyracore import` calls the repair after that reimport. An Instance made
before the change holds no copy of a summoned spawn of a type it did not copy, so a script cannot
show that spawn there until the Instance resets.

Imported content wins over the re-seed. A seed that writes real ids skips once the importer has
stamped its family in `game_import_meta`; `seed_curated_content` in `module/src/seed.rs` holds the
list. The `SPELL_GROUPS` rules are written on every Shard; the importer does not import spell groups.
Fixtures on Fixture-Reserved Identifiers are written only by a Module built for tests and by
`debug_seed_scenario_fixtures`.

### Removing a table

A publish drops a table that the new rules no longer declare, but only while the table is empty. The plan
lists each table that goes. If one of them holds a row, the publish aborts, and the data and the running
rules stay as they were. The Native Host names every such table with its number of rows (`check_plan` in
`native-host/src/native/publish.rs`). A WASM Module, as in LyraCore 0.1, gets SpacetimeDB's own refusal,
which names only one: "Cannot remove table `…`: table contains data".

A Realm of LyraCore 0.1 keeps its database in 0.2, and the
[conversion](../native-host/tests/life.md#convert-a-realm-of-lyracore-01) follows the same rules as a publish. The
unit test `last_release` of the Module compares the tables with `module/tests/schema-0.1.json`, the record of the
last 0.1 Release, and names each table and column that an update would refuse. If it fails, change your table, not
the record. If a 0.1 Release already empties a table that you remove, name both in the test. After a new 0.1 Release, take its Host and Module and write the record again:

```bash
curl -s "http://127.0.0.1:3000/v1/database/<shard>/schema?version=10" |
  python3 scripts/record-schema.py > module/tests/schema-0.1.json
```

A Volatile Table goes together with its rows. The rules hold them, so the Host counts none. A scheduled
table is removed the same way as any other, with its schedule. A table that stays cannot lose its
`outbox(...)` attribute; that needs a manual migration, which SpacetimeDB does not run.

Drop an outbox table only when each of its delivery streams has every message acknowledged. The
drop keeps the table's `st_outbound_stream` rows. When the host starts, it resumes each stream
with an unacknowledged message, fails to read the dropped table, and stops delivery for every outbox
of the Shard. To check, read the table's `table_id` from `st_table`, then each `st_outbound_stream`
row with that `outbox_table_id`: `ack_prefix` must equal `next_seq` minus 1. A table with no stream
row never sent a message.

Dropping a table puts a disconnect of every client in the plan, so the plan is client-breaking and
ends every World Session on the Shard. `policy=Compatible` refuses it, and `spacetime publish --yes`
accepts it. `module/tests/native_debug_gate.rs` publishes each case.

Remove a table in two releases. One release is enough only when no Module that a Shard may still
run writes the table, so that it is already empty on every Shard. Count the table's rows on every
Shard before that publish.

A patch release never deletes a declaration ([Changes inside a release
line](#changes-inside-a-release-line)). So a patch can be release N below, and release N+1 belongs
to a later line. The migration guide of that line must say that a Realm runs release N, or a later
release of its line, first.

1. Release N stops every write to the table and adds a step to `debug_repair_after_publish` that
   deletes its rows. If the table has a `character_owned!(delete, …)` sweep, release N
   also adds it to `TRANSFER_TABLES_OLD_BLOBS_MAY_LACK` in `module/src/transfer/transport.rs`; see
   Character Transfer below. Publish release N to every Shard and call `debug_repair_after_publish`
   on each, which deletes any rows the table still holds.
2. Release N+1 deletes the declaration. Publish it as a planned update with gameplay closed.

A Shard that skipped release N, or that gained a row after its repair, makes release N+1 abort
without touching data. Publish release N there or call the repair again, then retry.

Also check these before release N+1:

- **Character Transfer.** `module/build.rs` builds the Transfer manifest from the
  `character_owned!(delete, …)` sweeps, and each blob carries an entry for every manifest table even
  when it has no rows. Release N accepts a blob from release N+1 that lacks the table, because the
  table is in `TRANSFER_TABLES_OLD_BLOBS_MAY_LACK`. Release N+1 must accept a blob from release N
  that still names the table and refuse one that carries rows for it. List the removed table in
  `TRANSFER_TABLES_DROPPED` to handle both cases. A Shard still
  on the release before N refuses a blob from release N+1, which is one more reason release N must
  reach every Shard before release N+1 reaches any. Delete a dropped-table entry once every Shard
  runs release N+1 and no Escrow from release N remains.
- **A split Realm.** Shards are published one by one, so Shards on N and N+1 exchange Transfers and
  IDC calls for a while. Both rules above must hold in both directions.
- **A Transfer in flight.** `begin_transfer` stores the blob before the publish and the import can
  run after it, on either release.
- **Upgrade tests.** A test that publishes an old Module, writes rows, and then publishes the current
  Module skips release N. It must empty the dropped tables first, as the repair would.

The outbox removals below follow [ADR 0010 decision
6](adr/0010-peer-call-channel.md#6-upgrade-keep-drain-drop): publish A writes nothing new to the
outboxes and keeps their receivers, so queued rows still deliver; publish B deletes them. Before
publish B, on every Shard:

- every Shard already runs publish A, because an older Module still writes these tables;
- `SELECT COUNT(*) AS n FROM <table>` returns 0 for each table the note names;
- on a Shard that ever held a Shard role, each outbox's delivery streams pass the check above.

Publish B is client-breaking: batch it with the other drops, with gameplay closed. A Shard that
never held a Shard role never wrote these tables, so there publish A and publish B may be one
publish.

### Volatile Tables

A [Volatile Table](../CONTEXT.md#realm-topology) loses its rows at every restart;
[ADR 0013](./adr/0013-volatile-tables.md) says which state may live in one. To make a table volatile,
give it the stored name `volatile_<accessor>` and list it in `VOLATILE` in
`module/src/restart_tables.rs`. If a restart must bring its rows back, `module/src/shard_start.rs`
builds them from durable ones. The Host compares that list with the tables of the compiled Module at
every publish and every start. A difference fails the publish or keeps the Shard closed, and the error
names the table: "`volatile_rewards` is volatile and not listed", or "is listed and not volatile". A
table whose name starts with `volatile_` by accident, in Core or in a Package, needs another accessor.

A subscription update carries the stored name, so the Native Host and any other reader of raw updates
must expect it for a volatile table. Module code and SQL use the accessor.

That replaces the table, so a Shard whose old table holds a row refuses the publish
([Removing a table](#removing-a-table)). **0.1.0 is the first release with Volatile Tables, so a Realm
from before it cannot move to it.** A publish over such a Realm stops with "Cannot remove table `…`:
table contains data" and leaves the old Module running. There is no migration.

Run the Module on the Native Host of the same release. A Host without
`native-host/volatile-tables.patch` keeps these tables on disk and never starts the Shard: its log
repeats "this Shard has not started" once a minute, no creature moves, and `debug_repair_after_publish`
fails with the same error. Open the Realm with the right Host, whose Shard Start empties the tables.

A publish ends with the Shard Start. A reload of `dev watch` does not run it, so a new Volatile Table that
the Shard Start fills stays empty until the next publish or restart.

With native rules, a Volatile Table can keep its facts in a type of the rules, its `Home`:
`#[table(…, home = T)]`. Rules use `home()` and `home_mut()`. `count()` and `clear()` also work. Do not use
the other handles for rows, nor `on_write`: they panic. SQL, a new subscription and a whole reload still see
rows, and each of them reads the whole table. After that, a commit tells a subscription only what changed.
A query that filters by an index is dearer than one without: it first makes a copy of the table with all
its indexes. So does an SQL statement that writes. A join makes one for each row of the other table, also
at a commit. The Host shows no row count for such a table.

### The last id of an AOI Grant

With native rules an [AOI Grant](../CORE_TERMS.md#aoi-grant) keeps five bytes of its id. They last about
22 years at 1,000 new Grants a second. After the last id, the next new Grant disconnects every player, and
so does each login from then on. The Host log repeats "a Grant with an id of five bytes". A restart does not
help, because the Host saves the position of the sequence. Set it back, also while the Host runs:

```sh
lyracore sql "UPDATE st_sequence SET allocated = 1 WHERE sequence_name = 'volatile_game_aoi_grant_id_seq'"
```

Players can log in again at once.

### Restoring a Shard of a split Realm

Restoring any Shard of a split Realm from a backup breaks its delivery streams to and from every
Peer Shard. Each database records, in its own system tables, the last sequence it applied from
each sender (`check_idc_stream_seq`, `crates/core/src/host/module_host.rs:2623` at SpacetimeDB
v2.14.0) and the last sequence each target acknowledged (`record_delivery_response`,
`crates/core/src/host/idc_actor.rs:648`); a restored database holds older values of both, so its
new messages reuse sequences its peers already applied and are answered with an older message's
outcome or refused for ever as already acknowledged, and its peers' next messages arrive past the
sequence it expects and are refused as out of order for ever. No reducer and no Operator command
repairs a stream. A backup of a split Realm's Shard is a recovery path only when every Shard of the
Realm is restored from backups taken at one quiet point, with gameplay closed and no outbox row
pending on any Shard. Any other restore of one Shard needs a reviewed migration of its streams.

### Legacy terrain

Terrain moved into Geometry Generations ([data ingestion](data-ingestion.md#geometry-generations)).
`game_terrain_chunk` and `game_terrain_deep_water` keep their declarations, and nothing writes them
outside the `debug_put_legacy_terrain` test fixture (`package_test_fixture` only). They differ from
[Removing a table](#removing-a-table) in one way: a map without an active terrain generation still
reads them, so `debug_repair_after_publish` does not empty them. The terrain import deletes a map's
legacy rows once that map's generation is active, through `remove_legacy_terrain`, which refuses a
map that has none. A Shard whose legacy tables still hold rows for a map nobody reimports keeps
reading them.

The release that deletes their declarations, and with them the legacy read in `terrain.rs` and
`debug_put_legacy_terrain`, waits for:

- every Shard to hold no row in either table ([the rollout](operations/terrain-rollout.md#upgrade)
  lists the maps left and what to do for one the profile no longer names). A Shard that still
  holds rows makes that publish abort without touching data;
- the Package API to drop its `TerrainChunk` and `game_terrain_chunk` exports
  (`module/tests/package_api/contract.rs`), a contract change for Packages;
- no Package to name the table. The playerbots load fixture writes `package::fixture::put_terrain_cells`.

A fixture never writes terrain or navigation on a Shard that imported it. The fixtures, and the
`package::fixture` terrain and navigation operations that every `debug_reducers` build carries,
write only into a map's fixture generation, and refuse while the Shard holds any imported
generation of their kind, on any map, or any legacy row of their kind. The check is per Shard: an
Instance Shard of a split Realm imports neither terrain nor navigation, so an Operator-only Package
fixture can still write there.

### Legacy navigation

Navigation moved into Geometry Generations as terrain did, and `game_nav_chunk` follows the
[legacy terrain](#legacy-terrain) plan: it keeps its declaration, only the
`debug_put_legacy_navigation` test fixture writes it, a map without an active navigation
generation still reads it, `debug_repair_after_publish` does not empty it, and the navigation
import deletes a map's rows through `remove_legacy_navigation` once that map's generation is
active.

The release that deletes its declaration, with the legacy read in `nav.rs` and
`debug_put_legacy_navigation`, waits for every Shard to hold no row in it
([the rollout](operations/terrain-rollout.md#navigation) lists the maps left), for the Package API
to drop its `NavChunk` and `game_nav_chunk` exports (`module/tests/package_api/contract.rs`), and
for no Package to name the table. The playerbots fixtures write through
`package::fixture::put_navigation_cells` and `remove_navigation_cells`; its transfer upgrade test
still imports through the pinned predecessor Module's `import_nav_chunks`, which writes the legacy
table before the upgrade it tests.

The navigation fixtures follow the rules [legacy terrain](#legacy-terrain) states for fixtures.

### Resurrection offers

`game_resurrect_request` appends `health` and `mana` with zero defaults. Pending offers with zero
health use the old percentage on acceptance. Reimport the `spell` family after publication so
effect 113 carries flat mana and restores flat health. Older spell rows treat it as a percentage.

### Vendor stock migration

`game_npc_vendor` end-appends `restock_seconds` and `stock_flags` with typed zero defaults, and the
private `game_vendor_stock` table starts empty. A Shard Start clears it; reconnects and Module
publication within one Host process retain it.

Reimport the `items` Import Family once, with the updated importer and the same `--dbc` directory,
to gain stock and restock. It is a cold import of the item catalogue, creature loot and vendor
offers, and it clears current stock counters. Item templates at or above the Operator Template
Range floor survive, with the loot and offers that refer to them. Before its first write, the
importer refuses a plan that would leave an owned Item or a retained loot or offer row without an
item template, so a source entry removed from the new catalogue can block the import; resolve it
through a reviewed content migration. Package claims replay only with `--packages`, and replay does
not restore Operator edits. Without the reimport, a zero restock interval keeps purchases as before:
the list shows the configured maximum and a purchase consumes no stock. Rust Packages that construct
`NpcVendor` must supply both fields.

Stock belongs to a vendor spawn and item, independently of other spawns with the same entry or
shared offers. Ordinary death, corpse removal and respawn retain stock and elapsed time. Removing
the spawn or its Instance discards stock. These lifetimes follow the in-memory creature object in
vmangos; LyraCore does not implement vmangos grid unloading. Server restart restores full stock.
The counter is lazy: each elapsed interval restores `buy_count` items, capped at the maximum.
A partial refill observed by a list read or buy check resets its timestamp to that request,
discarding the remainder. A refused buy can still observe restock, including this timestamp reset.
It never pays for, stores or consumes the refused purchase. A failure during storage commit rolls
back the payment, stock debit and queued acknowledgement together.
A successful purchase resets the timestamp and selects the next interval. Offer flag 1 selects
80 through 120 percent of the interval; flag 2 scales it above 2500 active, unqueued World Sessions.
Integer truncation occurs after each scaling operation. A computed zero interval is floored to one
second to avoid the Reference Server's division by zero for such source inputs, as agreed by the
maintainer.

These rules come from `Creature::GetVendorItemCurrentCount`, `UpdateVendorItemCurrentCount`,
`VendorItemCount` and the creature destructor at
[vmangos d9173eca](https://raw.githubusercontent.com/vmangos/core/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/game/Objects/Creature.cpp).
List zero counts remain visible, as in
[`SendListInventory`](https://raw.githubusercontent.com/vmangos/core/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/game/Handlers/ItemHandler.cpp).

### Arathi Basin migration

`game_arathi_basin`, `game_arathi_node`, `game_battleground_opening` and `game_battleground_score`
are new private tables, and `game_battleground_object` gains the `by_event` and `by_copy` indexes.
No column is added and no table removed, so World Sessions stay connected, and
`debug_repair_after_publish` has nothing to arm. On a Realm of one Shard a publish alone opens the
Arathi Basin queue and gives Warsong Gulch Marks of Honor and capture reputation; a battleground
that ended before the publish shows an empty final scoreboard until it closes. Then import
`--family battlegrounds`, with the Realm's `--world-profile`, for the seven Arathi Basin
`broadcast_text` lines; until then those lines are missing and the Module logs each one.

### Attack time migration

`game_world_entity` gains `swing_time_ms` and `off_hand_swing_time_ms`, END-appended with default 0.
They are derived: publish repair and world entry recompute them, and they do not cross Character
Transfer. No reimport is owed.

### Base reputation migration

`game_faction` gains `base_standing_2` to `base_standing_4`, `base_race_mask_1` to
`base_race_mask_4` and `base_class_mask_1` to `base_class_mask_4`, end-appended with default 0.
Until a `dbc` reimport every mask is 0, so slot 1 admits every Character, and a Character counts as
Friendly to the other team's capital cities (their slot 1 holds 3100) and their vendors, taxis and
quest givers serve it. Reimport the `dbc` family straight after the publish.

Every `game_player_reputation` row written before the reimport holds slot 1's base. The `dbc` stamp
from `stamp_import_meta` runs a one-shot repair that sets each row to `standing - base_standing +
the Character's base`, clamped, and records `repair_base_standing` in `game_import_meta` so it
never runs again. It skips, and records nothing, until some reputation faction has a non-zero mask,
and while any Character with a reputation row is in Transfer; a later `dbc` stamp then runs it. Do
not write rows on new masks before the stamp: the repair would shift them too. Move no Character
between Shards until both Shards have run the repair, because a Transfer carries its rows unchanged.

### Battleground migration

The private tables in `module/src/battleground/tables.rs` and the scheduled
`game_battleground_tick` are new and start empty; the tick arms itself when a Character queues. A
publish alone keeps every battlemaster answer empty, because `game_battleground_template` is empty.
From the publish on, a Character stored on map 30, 489 or 529 that no battleground admits enters the
world at its home. A Realm with a Realm Shard keeps every old answer on every Shard, after the
import too; see [Battlegrounds](instance-lifecycle.md#battlegrounds).

Then, with play stopped as for any base import and with the updated importer:

1. Publish the Module first: the `battlegrounds` Import Family loads through the Row Loader, which
   refuses a Module without its tables.
2. Reimport `spell` with `--dbc` for the four new `game_spell.aura_interrupt` bits ([Aura interrupt
   bits](schema.md#aura-interrupt-bits)). Until then a flag carrier keeps its flag when it mounts,
   stealths or gains a school immunity.
3. Import `--family battlegrounds` with the Realm's `--world-profile`, or run the full
   `import-world.sh` with it in `WORLD_PROFILE`, which does both. The family names flags, gates,
   buffs and spirit guides by the guids the `creatures`, `gameobjects` and `dbc` families already
   wrote, so those must come from the same World Source and a World Import Scope that holds map 489.
   On a narrower scope the family reports each missing spawn as `battleground_event_spawn_absent`;
   widen the scope and reimport `creatures` and `gameobjects` first.

### Buyback migration

`game_buyback_item` and `game_buyback_state` are new private tables. The legacy
`game_character_buyback` table keeps its schema; its snapshots cannot restore Item identity and are
discarded by the repair reducer or the Character's next login. The repair reducer ends connected
World Sessions that have no `game_buyback_state` row, so run it before play resumes, even when the
legacy table is empty.

The Character Transfer table list now carries buyback. A blob with an older manifest imports with
both tables empty. A native World Port requires the original buyback session row and refuses
import atomically if it is absent; an older destination refuses the new manifest tables. Update
both Shards before moving active World Sessions. The older Item row codecs remain explicit in
`module/src/transfer/legacy_item_rows.rs`.

### Call for assistance migration

`game_faction_template` gains `flags`, end-appended with default 0, and the private one-shot
`game_creature_assistance_call` schedule starts empty. Reimport the `dbc` family straight after the
publish. Until then no creature answers a Call for Assistance.

### Spell cooldown migration

`game_spell.recovery_ms` and `game_spell_cd.item_id` append with zero defaults. Reimport
`spell` after publishing and regenerate spell inserts from a fresh Base Snapshot. Until then,
a category that masks a shorter or equal spell timer supplies the entire recovery. Existing
cooldowns keep their deadlines and have no source Item entry.

### Spell cost migration

`game_spell` appends `base_level`, `cost_per_level`, `cost_percentage` and
`cost_per_second_per_level` with zero defaults. Reimport `spell` after publishing to activate
these costs. Regenerate spell inserts from a fresh Base Snapshot.

### Spell minimum range migration

`game_spell.min_range_yd` is appended with default 0. Reimport `spell` after publishing to
restore minimum ranges from SpellRange.dbc. Older rows keep their previous unrestricted minimum
until reimport. Regenerate spell inserts from a fresh Base Snapshot to carry the new column.

### Channel per-second cost migration

`game_spell.cost_per_second` is END-appended with default 0. Until a `spell` reimport, Health Funnel
and Reconstruct cost nothing per second; reimport `spell` before play resumes. A Package Delta
written before this revision has no `cost_per_second`; emit it again from a Base Snapshot of this
revision, or set the field, before you apply it.

### Charm migration

`game_charm`, `game_creature_charm_spell` and `game_native_client_mover` are new private tables
([charm](schema.md#charm)). No existing table changes, so the publish disconnects no client and
needs no repair. `game_charm` is in `MANIFEST_EXCLUDE`, so Transfer blobs do not change and Shards
on either release exchange Characters. No Native Host update is needed: the Host already relays a
session's movement under the unit its Motion Permit names.

Reimport `spell`, then `pets`. Until `spell` is reimported, a charm or possess effect keeps the
`M_POLY` class and holds its target in place as a polymorph would, as before. After it, the effect
has class `M_CHARM` and charms; a control Aura cast before the reimport keeps `M_POLY` until it
ends. Until `pets` is reimported, `game_creature_charm_spell` is empty and a charmed creature's bar
holds its command and reaction buttons and no spell.

CMSG_SET_ACTIVE_MOVER no longer answers with a System Message, and CMSG_FAR_SIGHT gets no reply.

### Chest despawn and spawn respawn range migration

`game_gameobject` gains `respawn_min_secs` and `respawn_max_secs`, end-appended with default 0, and
`despawned`, default false; both keep an older row working as before. Reimport the `gameobjects`
Import Family so each source spawn carries its own vmangos respawn range. A Package that builds a
`GameObject` row must set the three new fields, so its branch pins a Core revision with them.

### GameObject pool migration

`game_gameobject_pool_member` gains `rotation_0` to `rotation_3`, `respawn_min_secs` and
`respawn_max_secs`, end-appended with default 0, and the private `game_gameobject_pool_link` and
`game_gameobject_pool_copy` tables start empty. `game_gameobject_pool.in_place` keeps its column
but nothing reads it. Without a reimport every imported chest, herb and ore placement stays a
static spawn.

Publish the Module before you reimport: the importer calls the new `arm_pools` reducer. The
`gameobjects` reimport replaces every pool row, including the seeded pool, writes no static spawn
for a pooled placement, and rolls the open-world pools through `arm_pools` in batches of at most
250 objects. About 6,700 of the 32,550 pooled placements in the full world are up afterwards; a
rerun rolls each pool once again, never twice over. `arm_all_pools` refuses a Realm with more than
250 top-level pools. A running Instance loses its objects to the reimport and gets them back when
it is created again.

### Game event migration

The private `game_event`, `game_event_link`, `game_event_pool`, `game_event_status` and
`game_event_override` tables and the `game_event_schedule` scheduled table are new and start empty.
A publish alone changes nothing a player sees. Call `debug_repair_after_publish`, which arms the
Game Event pass.

Then import in one of these orders, with the updated importer and [the Realm's
`--world-profile`](data-ingestion.md#reimport-with-the-realms-profile) (`WORLD_PROFILE` for the
script):

1. The full `import-world.sh` run. Its links are written before the spawn batches, so every spawn
   and pool comes up in its event's state.
2. `--family creatures` or `--family gameobjects`. Each also writes the `events` family before its
   spawn batches.
3. `--family events` alone. It clears `game_event_status`, and the minute pass then brings the
   existing world to each event's state at most 500 changes a minute, so the full world settles
   within about half an hour.

Operator holds survive an import; `debug_event_clear` releases a hold whose event an import
removed.

### Game event condition migration

`game_creature_loot` and `game_fishing_loot` gain `event_entry`, `event_reversed` and
`equal_chance`, end-appended with defaults 0, false and false. Rust Packages that construct
`CreatureLoot` must supply all three fields. The stored EventAI `EventPredicate` gains
`GameEventRunning` and `GameEventNotRunning` after its existing variants. Appended variants
disconnect no client while the type keeps its size and alignment (see [command lists in
EventAI](data-ingestion.md#command-lists-in-eventai)); the new columns disconnect every client. The
publish deletes no data. `game_gossip_condition` gains kind 12 as data.

Until a reimport, event loot drops all year, type-12 gossip options stay hidden and EventAI rules
on an event stay out. Reimport `items` for creature loot (a cold import; see [vendor stock
migration](#vendor-stock-migration)), `loot` for fishing loot, `gossip` for gossip conditions and
`creature-ai` for EventAI rules. Each family takes effect alone.

### Game event creature data migration

The private `game_event_creature_data` table starts empty, and `game_event_status` gains
`next_creature_data_id`, end-appended with default `u64::MAX`, so an older status has no creature
data work left. Run `--family events` again with the updated importer and the Realm's
`--world-profile` (a `creatures` or `gameobjects` import also writes it); the next minute passes
bring each living creature with a row to its running events' data.

### Game event mail migration

The private `game_event_mail` and `game_event_started` tables start empty. Run `--family events`
again with the updated importer and the Realm's `--world-profile`. An imported row for an event that
is already running sends nothing until the event's next start, as vmangos does.

### Game event mailing migration

The private `game_event_mailing` table starts empty. An event already running at the publish has no
mailing. A mailing copies the values of its `game_event_mail` row, so an import that replaces the
mail rows leaves a queued mailing as it was.

### Game event quest and vendor migration

The private `game_event_quest` table starts empty, so every quest is offered, as before. Run
`--family events` again with the updated importer and the Realm's `--world-profile`. A vendor
offer's event now rides on its condition; see [condition migration](#condition-migration).

### Chest money and item loot migration

`game_item_template` gains `lock_id`, `money_min` and `money_max`, and `game_gameobject_template`
gains `money_min` and `money_max`, all end-appended with default 0. The public `game_item_loot`
and private `game_loot_money` tables start empty. Until the reimport every clam, lockbox and coin
pouch opens to an empty Loot Window, with no Lockpicking check, and release destroys it. Reimport
the `items` and `loot` families before players can reach the Realm, and `gameobjects` for chest
money.

`game_loot_money` is a Character-owned Transfer table. A blob from an older source imports with no
purse rows. An older destination refuses the new manifest, so update both Shards before moving
active World Sessions.

### Split Realm preferences

The Realm owns global sections and tutorial words. On entry and Transfer, the receiving
World replaces its cached preferences with the Session snapshot, including resets and
removed sections. Character-specific sections stay with the Character.

### Account data migration

`game_account_data` and `game_character_account_data` are new tables, so World Sessions stay
connected. `game_character_account_data` goes into `TRANSFER_TABLES_OLD_BLOBS_MAY_LACK`: an older
destination refuses a blob that names it, so update every World Shard before you move active World
Sessions.

### Client request migration

`game_page_text` (Row Loader table of the `items` family), the Character-owned
`game_character_client_state` and `game_account_tutorial` are new tables. No column is added and no
table removed, so World Sessions stay connected.
Reimport the `items` family: until then every book, plaque and letter reads "Item page missing.".
`game_character_client_state` goes into `TRANSFER_TABLES_OLD_BLOBS_MAY_LACK`, so a blob from before
the publish imports with no state; an older destination refuses a blob that names it, so update every
World Shard before moving active World Sessions.

Run `debug_repair_after_publish` once on every World Shard after the publish, before you move a
Character or open the Shard to gameplay. Without it every existing Character stops
shooting, because a ranged attack spends only the chosen ammunition and no Character has one, and
every Account sees each tutorial hint again. The repair makes each Character without a client state
row choose the carried projectile it would have shot, a launcher-fitting one first, and marks every
hint seen for each Account that owns a Character. On a split Realm the Realm Shard uses its
Character directory for tutorials and World Shards repair ammunition. The `client_state_backfill`
stamp in `game_import_meta` stops a second run, which would choose again the ammunition a
Character put away.
Delete the stamp only to run the backfill again on purpose.

Nothing else moves from before the publish. A Character keeps no marked-inactive faction or action
bar toggle until its client sets one.

### Condition migration

`game_creature_loot`, `game_pickpocket_loot`, `game_gameobject_loot`, `game_item_loot`,
`game_skinning_loot`, `game_fishing_loot`, `game_corpse_loot`, `game_npc_vendor`,
`game_quest_template` and `game_areatrigger_teleport` gain `condition_id`, end-appended with
default 0, and the private `game_event_vendor_item` table is removed: the publish disconnects every
client. The stored EventAI `EventPredicate` gains `Condition` after its existing variants. Rust
Packages that construct these rows must supply `condition_id`. No repair is owed.

Until a reimport no row has a condition: every loot row drops for everyone, every offer is sold,
every quest and portal admits, and creature and fishing loot tied to a Game Event drops all year.
Reimport `gossip` first, since every caller reads its conditions, then `items` (creature loot and
vendor offers; a cold import), `loot`, `quests`, `globals` and `creature-ai`.

Run the publish and at least the `gossip`, `items` and `loot` reimports in one maintenance window.
The publish stops reading `event_entry` and `event_reversed`, and nothing replaces them until those
reimports run: in between, festival vendor goods are sold and Game Event creature and fishing
loot drops whether its event runs or not.

### Corpse AOI migration

`game_corpse` has a map, Instance and `cell` index, and its `cell` default 0 is a valid cell (see
§1 item 2). `debug_backfill_cell_ids` restamps corpse positions with the other spatial tables.

### Creature formation migration

Publish the Module before running the updated Importer. Reimport the `creatures` family on
each Shard to populate `game_creature_formation.options` and include groups that only send
death notifications. Older rows retain movement until reimport. Reimport `creature-ai` for
trigger 32. Schedule downtime because the creatures import despawns every live creature.

### Linked creature spawn migration

Publish the Module before importing with the updated Importer. The new private
`game_creature_spawn_link` table starts empty. Reimport the `creatures` family on every Shard
to populate it from `creature_linking` and `creature_linking_template`. Until then followers
spawn independently. Plan for downtime because the reimport despawns every live creature.

### Linked creature aggro migration

The new private `game_creature_aggro_link` table starts empty, so no publish disconnects anyone.
Reimport the `creatures` family to fill it from the aggro bits of `creature_linking`; until then
a linked creature does not follow its partner into a fight. The same reimport sets the
`NO_LEASH_EVADE`, `ALWAYS_RUN` and `INVISIBLE` traits from `flags_extra`; a live creature takes
them at its next respawn.

### Creature call for help migration

`game_creature_template` gains `call_for_help_range`, END-appended with default 5.0, vmangos's
in-code default; 0 turns Call for Assistance and Call for Help off. Reimport the `creatures` family
to fill each template's own range. The Operator Content API does not carry it.

### Creature mana migration

`game_creature_template` gains `mana`, `max_level_mana` and `unit_class`, and
`game_creature_level_stats` gains `mana`, `intellect` and `spirit`, all END-appended with default
0. Until a `creatures` reimport every creature keeps zero mana; the reimport respawns every
creature. The Operator Content API does not carry the template columns.

### Creature rest state migration

`game_creature_template` gains `mount_display_id`, `aura_1` to `aura_4`, `damage_school`,
`immunity_flags`, `spawn_spell_id` and `traits`; `game_creature_spawn` gains `wander_distance`,
`respawn_max_secs`, `spawn_flags`, `stand_state`, `sheath_state`, `emote_state`,
`mount_display_id`, `aura_1` to `aura_4`, `health_percent` and `mana_percent`; `game_world_entity`
gains `emote_state`, `melee_school` and `traits`; `game_combat_event` and `game_combat_event_live`
gain `school` and `resisted`; `game_creature_ai_returning_home` gains `rests`. All are END-appended
with defaults, and the publish disconnects every client.

Reimport the `creatures` family on every Shard. Until then creatures have no traits, no rest state,
a 6 yard wander and one respawn delay. The reimport respawns every creature. The Source Profile now
approves `creature_addon` and `creature_template.mount_display_id` and `damage_school`.

A Package Delta may claim every new template and spawn column. The Operator Content API carries
none of them: an update keeps the row's own. A new `respawn_secs` from either, without a
`respawn_max_secs`, clears the range.

### Creature school immunity migration

`game_creature_template` gains `school_immune_mask`, END-appended with default 0 (no immunity).
Reimport the `creatures` family to fill it. The Operator Content API does not carry it.

### Creature spell list migration

The public `game_creature_spell_list` and `game_creature_spell_list_slot` and the private
`game_creature_spell_list_state` start empty; a publish alone keeps every Flat Cast. Reimport the
`casts` family with the importer of the same checkout to fill the lists. The reimport clears
`game_creature_cast` and `game_creature_spell` and writes no row to either; Package replay
restores Package rows. A creature whose entry has a row in either table keeps its Flat Cast and
runs no list ([schema](schema.md#creature-spell-lists)).

Merge the pet spell casting change before a `casts` reimport: a pet takes its spell from its
template's `game_creature_cast` row, which the reimport no longer writes for a list template. A
Package `update` of a `game_creature_cast` row needs the base row, and no list template keeps one;
a Package gives such a creature a Flat Cast with `game_creature_spell` rows.

### Scripted creature spell list migration

The Module appends `SetSpellList` to `CreatureInstruction` and encodes the relay command in
[`steps_bsatn_v1`](#relay-definition-migration). Existing rows keep their variant numbers.
No spell list backfill is needed.

Publish the Module first. On each Shard reimport `--family casts` to load lists that only scripts
name, then `--family creature-ai`, both with the same importer, the Realm's `--world-profile` and
the usual Package replay. See the [Flat Cast replacement
rules](data-ingestion.md#full-source-import) before reimporting. The Module rejects missing lists at
definition load. An older Module refuses the new instructions. Until the scripts are reimported,
previously refused rules stay out.

### Creature template equipment migration

The public `game_creature_equipment` table starts empty, and `game_encounter_equip` gains
`main_hand_item`, `off_hand_item` and `ranged_item`, END-appended with default 0. Reimport the
`creatures` family to fill the table; the reimport despawns every creature and the respawn pass
brings each back armed. Nothing arms a living creature in place.

### Dead peer outbox removal

The `game_character_directory_update` and `game_selection_reply` outboxes are removed, with their
`idc_character_directory` and `idc_selection_reply` reducers. No release since 2026-11-02 writes
either table, and the host deletes an outbox row when it delivers it, so both are already empty on
every Shard. One release is therefore enough, not the two in [Removing a table](#removing-a-table).

Before the publish, run on each Shard:

```sql
SELECT COUNT(*) AS n FROM game_character_directory_update;
SELECT COUNT(*) AS n FROM game_selection_reply;
```

Both must return 0. A Shard where either holds a row refuses the publish and keeps its data. On a
Shard that once ran a split Realm, also check each table's delivery streams as [Removing a
table](#removing-a-table) says. Publish as a planned update with gameplay closed: the plan is
client-breaking, so it disconnects every client and ends every World Session. No repair is needed.

### Package outbox removal

Package Character creation, Package guild actions and Package relocation send [Peer
Calls](architecture.md#peer-calls). This release is publish A ([Removing a
table](#removing-a-table)) for the six tables below; a resend of a queued row goes through
`game_peer_call`.

On a split Realm, a Shard on the older Module has no `idc_peer_call`, so calls to it are
Undelivered and resend every 30 seconds at most until it is published; a Package creation Request
or Grant, or a relocation Import, stays Pending meanwhile, and a Package guild request is dropped.

Do not delete a Shard's database while another Shard holds Peer Calls toward it. The host then
fails each delivery before any reducer runs and resends it forever at its own level; the Module
never sees a result, so no rule settles the call and the outbox stream stays blocked. Remove the
Shard from every Peer Shard listing first and let its calls drain or [abandon
them](character-transfer.md#abandoning-a-peer-call).

Publish B deletes `game_package_creation_delivery`, `game_package_creation_retry`,
`game_package_guild_delivery`, `game_package_guild_retry`, `game_package_relocation_delivery` and
`game_package_relocation_retry`, and their reducers.

### Peer message ceiling

Every message one Shard sends a Peer Shard is a row of an outbox table. SpacetimeDB 2.14 delivers
it as an HTTP POST of the row's argument columns, BSATN-encoded, to the target's
`call-from-database` route on the sending host's own port. The pinned Host (`REVISION` in
`native-host/prepare-host.py`) lifts axum's 2 MiB body limit only for publish, put, pre-publish and
reset (`crates/standalone/src/subcommands/start.rs`), so that route answers a larger body with 413.
The sending host reads a 413 as a delivery error (`client-api-messages/src/idc.rs`): it resends the
message forever and never calls the sender's `on_result`. Each outbox table holds one ordered lane
per target with one message in flight, so every later message of that lane to that Shard waits
behind it for good.

`crate::peer::queue` therefore refuses a row whose encoding exceeds the Message Ceiling,
`MESSAGE_CEILING_BYTES` in `module/src/peer.rs`: 1 MiB. The other half of the 2 MiB keeps the
receiving reducer's copies of its arguments small and leaves room for a layout change.
`outbox_ceiling_architecture_test` in `crates/lyracore-source-scan/src/tripwires.rs` fails when code inserts into an
outbox table any other way. Raise the ceiling only together with the Host limit.

A refused message commits nothing on its lane. What else happens depends on the lane:

| Lane | A message over the ceiling |
| --- | --- |
| Character Transfer (Peer Call kind 13 in `game_peer_call`) | Measured with a 64 KiB margin when the teleport is asked for, and checked again at departure; refused, or the source fence lifted and the Character turned back, see [a Character too large to Transfer](character-transfer.md#a-character-too-large-to-transfer) |
| Peer Calls (`game_peer_call`) | Settled at once as Abandoned by its kind's rule, with the size as the reason ([Peer Calls](architecture.md#peer-calls)) |
| Mail Parcels (Peer Call kind 12) | Sent with `peer_call::try_send`, which returns the size instead of settling the call. A new letter stays on the sending Shard until its Mail Expiry; a parcel waiting to route stays in `game_mail_forward_retry`. An error names it |
| Account updates, Realm deliveries, Package party commands | Dropped with an error in the log |
| Instance admissions (Peer Call kind 11) | Sent with `peer_call::try_send`; one over the ceiling refuses the entry, so the player sees "Unable to enter that dungeon" at once. An entry refusal over the ceiling is logged, and the entry's 60 s deadline settles it |
| Peer Reports (`game_peer_report`) | Never reached: a report is built under the ceiling less its row's other columns, and a single key or Group event too large alone is held or dropped; a refusal at the queue would reschedule the report |
| Old Group and guild snapshots (`game_world_party_update`, `game_world_guild_update`) | Only their kept retry reducers still write them, resending a snapshot that already reached its target once, so under the host's 2 MiB; one over the ceiling is dropped with an error, since a Peer Report carries the current state |
| Profile changes and reports, presence, commands | Each carries one Character's facts, one client request, or at most 128 profiles; a refusal is logged, or fails the request that sent it |
| Every other lane | The reducer that queued it fails and commits nothing |

Mail is the one store a player can grow without bound: a send is refused at the Mail Limit, but a
returned letter reaches its sender however full the mailbox is. A letter's size in a Transfer blob
varies with its contents. An auction attachment can carry the original Item and its paused temporary
enchantment alongside the Item GUID. The number of letters that fit depends on those contents and
the rest of the Character.

#### A Character too large to move

Its log line reads "Character N stays on this Shard, its Transfer refused: ...". Inspect the mailbox
and remove its oldest letters in batches, retrying the Transfer after each batch.

```sql
SELECT COUNT(*) AS n FROM game_mail WHERE recipient_guid = N;
SELECT id, money, cod, item_entry FROM game_mail WHERE recipient_guid = N;
```

```
spacetime --config-path .lyracore/native-cli.toml call -s http://127.0.0.1:3000 <shard> operator_delete_oldest_mail 'N' <count> false
```

With `false` it deletes only plain letters, oldest first, each with its Mail Timer and Item Text,
and skips any letter with an item, copper or cash on delivery. With `true` it also returns those
letters to their senders through the normal return path; one nobody can take back is skipped, never
destroyed. Quote the guid, as [the u64 rule](#2-tooling-gotchas) asks. A structural fix, sending a
Character's letters on the mail forwarding lane after its Transfer instead of in it, is left for a
later change.

#### A lane wedged before the ceiling

A message queued by an older Module can already exceed 2 MiB. Its lane shows it: the sending host
logs `idc_actor: ... retrying after ...` with a 413 for the same stream and sequence, and the
lane's `st_outbound_msg` row keeps that sequence with a growing `retry_count`:

```sql
SELECT stream_id, seq, retry_count, last_transport_error FROM st_outbound_msg;
SELECT stream_id, outbox_table_id, next_seq, ack_prefix FROM st_outbound_stream;
```

Do not delete the stuck outbox row. The host keeps the message's `st_outbound_msg` entry, its next
read of the lane finds no row, and the IDC actor stops: every outbox of the Shard stops delivering,
not only the wedged lane. Editing `st_outbound_msg` or `st_outbound_stream` by hand is not supported.

The way out is to deliver the message. Build the Host with the limit lifted on that route too, by
adding `db_routes.call_from_database_post = db_routes.call_from_database_post.layer(DefaultBodyLimit::disable());`
beside the four lines in `start.rs`, and restart the Host that serves the target Shard. The next
resend lands and its result settles as usual; the lane resumes. Then return to the normal build.
This recovery is not tested.

### Transport boarding migration

The private `game_transport_boarding` table starts empty, so a Passenger aboard at the publish has
no boarding point: if a crossing to another Shard refuses it for its size, it goes to a graveyard
of its team. Both the boarding point and the one-shot refresh marker are in `MANIFEST_EXCLUDE`.

The private `game_saved_passenger` table travels with the Character on login. Older blobs arrive
without an attachment. Publish all World Shards before reopening gameplay because older Shards
refuse the new manifest. Riders who logged out before the update have no saved ship or offset.

### Publishing this release

This release needs a new Realm; see [Volatile Tables](#volatile-tables). The order below was written
for updating older Shards, which can no longer take it.

This release carries ADR 0010 steps 2, 3 and 4.1, Realm Fan-outs with Parked Lines, and the
terrain and navigation Geometry Generations. Publish it once, in this order:

1. Close gameplay. The Party, Guild and Auction notes need it: a command still queued in an old
   outbox could land after a newer one sent as a Peer Call.
2. Publish every World Shard, then the Realm Shard, in one window; publish A of every step is in
   this one Module. World Shards go first so that no Realm Fan-out reaches a World Shard that cannot
   run it ([Realm Fan-outs](#realm-fan-outs)).
3. Run [After every publish](#after-every-publish). Reimport terrain and navigation when you choose;
   until then each map keeps its legacy rows ([Legacy terrain](#legacy-terrain), [Legacy
   navigation](#legacy-navigation)).
4. Open gameplay.
5. Later, publish B of steps 2 and 3, in one client-breaking publish with gameplay closed ([Party
   outbox removal](#party-outbox-removal)).

The notes for this release, each of which this order satisfies: [Realm projection outbox
removal](#realm-projection-outbox-removal), [Presence outbox removal](#presence-outbox-removal) and
[Profile outbox removal](#profile-outbox-removal) (step 3); [Mail](#mail-outbox-removal), [Realm
communication](#realm-communication-outbox-removal), [Instance](#instance-outbox-removal),
[Auction](#auction-outbox-removal), [Guild](#guild-outbox-removal) and [Party](#party-outbox-removal)
outbox removal (step 2); [Realm Fan-outs](#realm-fan-outs); and, for step 4.1, [a stuck
Transfer](character-transfer.md#a-stuck-transfer), which adds no publish order.

### Realm projection outbox removal

The Realm Shard sends Groups, guilds, memberships, profiles and Package guild invitations to World
Shards as [Peer Reports](architecture.md#peer-reports). This release is publish A ([Removing a
table](#removing-a-table)) for the tables below; it keeps `idc_world_party_update`,
`idc_world_guild_update`, their result reducers and their retry reducers. A resent snapshot is
older than the reports that followed it, and the receivers' revision fences ignore what it would
undo.

On a split Realm, a World Shard on the older Module lacks `idc_peer_report`, so it sees no Group,
guild or profile change until it is published. Publish World Shards and the Realm Shard together.
The publish also builds a `replay_order` index on six tables, which reads each whole table during
the publish.

A World Shard skips Group events at or below the newest one it applied from each Realm Shard
(`game_peer_report_seen_event`). Group event ids come from the Realm Shard's `game_group_event`
sequence, so clearing a Realm Shard under the same identity, or restoring it from an older backup
(which also [breaks its delivery streams](#restoring-a-shard-of-a-split-realm)), restarts its ids
below that mark, and its World Shards skip its events in silence until the ids pass it. The
revision fences of Group, guild and profile projections break the same way. Clear a Realm Shard
only together with its World Shards' projections and `game_peer_report_seen_event`.

Publish B deletes `game_world_party_update`, `game_party_projection_retry`,
`game_world_guild_update` and `game_guild_projection_retry`, and their reducers.

### Presence outbox removal

World Shards report Character presence, guild facts and Package presence to the Realm Shard as
Character facts in [Peer Reports](architecture.md#peer-reports). This release is publish A
([Removing a table](#removing-a-table)) for `game_party_presence` and `game_realm_guild_presence`.
It also stops sending the Package Group presence command (`Action::Presence` in
`game_realm_party_command`) and the Package guild Request without an action (in
`game_peer_call`); the Realm Shard keeps applying both. Their handling can go once every Shard runs
this release, `game_realm_party_command` and `game_peer_call` are empty on every World Shard, and
`game_peer_call_retry` holds no Package guild call. The `Action::Presence` variant stays, because
removing it renumbers the variants after it.

On a split Realm, a Realm Shard on the older Module cannot decode the `CharacterFacts` report kind,
so it sees no presence from a published World Shard until it is published too. Publish all Shards
together.

Publish B deletes `game_party_presence` and `game_realm_guild_presence` and their receivers.

### Profile outbox removal

World Shards send Character profile changes, and full reports with their completeness marker, as
[Peer Calls](architecture.md#peer-calls) of the Character profiles kind. This release is publish A
([Removing a table](#removing-a-table)) for `game_character_profiles` and its retry table in both
directions; it keeps `idc_character_profiles`, its bare-list decode,
`character_profiles_answered` and `retry_character_profiles`.

On a split Realm, a Realm Shard on the older Module cannot decode the new kind, so profile changes
resend until it is published: cross-Shard lookups of new or deleted Characters, a creation whose
character-select request timed out, a new World Shard's names and names freed by deletions outside
the character-select screen all wait. Publish the Realm Shard and its World Shards together.

A World Shard keeps each deletion it reports in `game_unconfirmed_deletion` until the Realm Shard
accepts it, and every full report (`operator_report_character_profiles` on the World Shard)
carries those deletions again, so an abandoned profile call loses none.

Publish B deletes `game_character_profiles`, `game_character_profiles_retry`, the receiver with the
bare-list decode and the two reducers, and also needs publish A of [Realm projection outbox
removal](#realm-projection-outbox-removal) on every Shard. A `game_character_profiles_retry` row
that a refusal will never let land, such as a profile whose name conflicts, resends the same
payload every second; fixing the name does not change it. Give one up with
`operator_abandon_profiles_retry(id)` on its World Shard, which keeps its deletions, then run
`operator_report_character_profiles` there to send the current profiles.

### Mail outbox removal

Mail between Shards travels as [Peer Calls](architecture.md#peer-calls) of the Mail kind (12).
This release is publish A ([Removing a table](#removing-a-table)) for `game_mail_forward`; it keeps
`idc_mail_receive` and `mail_forward_answered`. `game_mail_forward_retry` stays: it is where a
parcel waits to route.

On a split Realm, parcels to a Shard on the older Module wait in `game_mail_forward_retry`,
routing again every 1 s to 30 s until that Shard is published. No Mail is lost or duplicated.
Publish the Realm Shard and its World Shards together.

Publish B deletes `game_mail_forward`, `idc_mail_receive` and `mail_forward_answered`.

Do not publish a Module from before this release while a Shard holds Peer Calls of the Mail kind:

```sql
SELECT COUNT(*) AS n FROM game_peer_call WHERE kind = 12;
SELECT id, call FROM game_peer_call_retry;
```

An older Module does not know kind 12. When such a call is refused, the older Module settles it with
no effect, and the parcel is lost with its money and Item.

### Mail layout changes

A Mail Parcel stores the whole `game_mail` row, in a Peer Call of kind 12 and in
`game_mail_forward_retry`. A publish that adds a column to `game_mail` or changes one makes every
waiting parcel unreadable to the new Module: it keeps the parcel and logs "Mail parcel N cannot be
read and waits" every minute, and the parcel blocks removing its Peer Shard. The unit test
`each_kind_keeps_the_payload_layout_its_number_names` fails on such a change. Such a change also
needs a new kind number for Mail. Before the publish, close Mail between Shards with gameplay closed
and wait until each query returns 0 on every Shard:

```sql
SELECT COUNT(*) AS n FROM game_mail_forward_retry;
SELECT COUNT(*) AS n FROM game_peer_call WHERE kind = 12;
SELECT COUNT(*) AS n FROM game_mail_forward;
```

A parcel that waits with that log line already has two causes:

- "cannot be read": the parcel was written by a Module with another `game_mail` layout. Publish the
  Module that wrote it again, let the parcel land, then publish the new Module.
- "cannot be sent": the parcel exceeds the [Message Ceiling](#peer-message-ceiling). A Mail holds at
  most 500 bytes of body and its Letter Copy text, so this comes from a fixture or a defect. Report
  it with the row; nothing sends it, and nothing deletes it.

### Realm communication outbox removal

Whispers and `/who` travel as [Peer Calls](architecture.md#peer-calls) of the Communication kind
(9). This release is publish A ([Removing a table](#removing-a-table)) for
`game_realm_communication_request`, `game_world_query` and `game_world_query_answer`; it keeps
their receivers and `realm_communication_answered` and `world_query_answered`.

On a split Realm, a Shard on the older Module cannot decode the new kind: a request to it shows
the player the unavailable notification, a query leaves it out of the reply, and an answer to it is
lost. Publish the Realm Shard and its World Shards together.

Publish B deletes the three outboxes and their five reducers.

### Instance outbox removal

Instance entry, admission, entry answers, resets and reset results travel as [Peer
Calls](architecture.md#peer-calls) of the Instance kind (11). This release is publish A ([Removing
a table](#removing-a-table)) for `game_realm_instance_entry`, `game_world_instance_entry`,
`game_instance_entry_answer`, `game_world_instance_reset` and `game_instance_reset_result`; it
keeps their five receivers and three result reducers.

On a split Realm, a Shard on the older Module cannot decode the new kind: an entry or admission to
it is refused, and a reset to it answers unavailable. The other way, an admission's answer to an
older World Shard is not resent, so the Character waits for the 60 s deadline and the host holds a
lease until the entry expires. Publish the Realm Shard and its World Shards together.

Publish B deletes the five outboxes, their receivers and result reducers.

### Realm Fan-outs

Realm chat lines and guild events that every member gets alike go as one `game_world_fan_out` row
per World Shard ([Fan-out](../CONTEXT.md#chat)) instead of one `game_world_delivery` row per
recipient, and a crossing Character's lines are handed back or parked ([Parked
Lines](../CONTEXT.md#chat)). The Fan-out change added these private tables:
`game_realm_fan_out`, `game_world_fan_out`, `game_realm_fan_out_retry`, `game_realm_fan_out_lane`,
`game_realm_handed_back`, `game_realm_fan_out_reaper`, `game_world_released_connection` and
`game_world_parked_line`, with the reducer `idc_world_fan_out` and the scheduled reducers
`recheck_handed_back`, `reap_realm_fan_outs`, `forget_released_connection` and
`expire_parked_line`. The publish removes nothing and disconnects no client. `game_world_delivery`
and its receiver stay, for replies to one Character and for rows queued before the publish, which
still deliver. Peer Call kind 9 gains the `HandBack` message; a Realm Shard on an older Module
refuses it, and that recipient misses the line.

A Realm Shard on this release sends Fan-outs that a World Shard on an older Module cannot run (it
has no `idc_world_fan_out`); they are refused, retried and expire after 15 seconds, so that World
Shard's Characters hear no Realm chat or guild events. A Realm Shard on an older Module still sends
one delivery per recipient, which a World Shard on this release runs. So:

- When the publish also carries ADR 0010 step 2 or 3, as this release does, follow [Publishing
  this release](#publishing-this-release): all Shards together, with gameplay closed, World Shards
  first.
- From a release that already has steps 2 and 3, publishing the World Shards first and the Realm
  Shard after, with gameplay open, loses no line.

A World Shard that is down holds the head row of its lane, so the host keeps every later row for
it; each one expires there unread when it returns, and fresh lines wait behind them. The Realm
Shard keeps at most 1,000 Fan-outs without a result per World Shard
(`SELECT world, queued, dropped FROM game_realm_fan_out_lane`) and drops new lines to it past
that, so its cost during a long outage is at most 1,000 rows of at most about 32 KB each. When the
World Shard returns, its Characters hear new lines once the backlog drains, about two seconds at
the measured lane rate; the lines spoken while it was down are lost, as they would be for a
Character who was offline.

### Party outbox removal

Group requests, Realm chat lines, Meeting Stone requests, the first leg of an Instance reset and
Package Group commands travel as [Peer Calls](architecture.md#peer-calls) of the Party kind (7).
This release is publish A ([Removing a table](#removing-a-table)) for `game_realm_party_command`;
it keeps `idc_realm_party_command` and `realm_party_command_answered`, so a command queued before
the publish still completes and its player hears its result.

On a split Realm, a Realm Shard on the older Module cannot decode the new kind: Group requests and
chat lines answer unavailable, and a Package Group command is logged and dropped. Nothing is
resent. Publish the Realm Shard and its World Shards together, with gameplay closed: a command still
queued in `game_realm_party_command` (a kick) could land after a newer Peer Call (an invite of the
same Character), and chat lines could reorder the same way.

This release completes ADR 0010 step 2. Publish B deletes the outbox and its two reducers, and can
drop every outbox of steps 2 and 3 in one client-breaking publish, with gameplay closed, once every
Shard runs each step's publish A.

### Guild outbox removal

Guild and petition commands travel as [Peer Calls](architecture.md#peer-calls) of the Guild kind
(8). This release is publish A ([Removing a table](#removing-a-table)) for
`game_realm_guild_command`; it keeps `idc_realm_guild_command` and its result reducer. A charter
Close or Reconcile waiting in `game_guild_transaction_retry` is sent again as a Guild call; if that
send fails, the row is deleted with an error log, and the Petition stays open until the
Character's next login reconciles its charters.

On a split Realm, a Realm Shard on the older Module cannot decode the new kind: a command answers
unavailable, a charter purchase or emblem refunds at once, and a Close or Reconcile resends until
it is published. Publish the Realm Shard and its World Shards together, with gameplay closed: a
command still queued in `game_realm_guild_command` could land after a newer one.

Publish B deletes the outbox and its two reducers. It also needs no `game_guild_transaction` row
with a refused Close or Reconcile, which only a Shard on the older Module writes:

```sql
SELECT guid, call_id, operation, outcome FROM game_guild_transaction;
```

### Auction outbox removal

Auction requests and answers travel as [Peer Calls](architecture.md#peer-calls) of the Auction
kind (10). This release is publish A ([Removing a table](#removing-a-table)) for
`game_realm_auction_request` and `game_world_auction_answer`; it keeps their receivers and result
reducers. `game_auction_retry` stays for its `Settle` rows; nothing writes a `Deliver` row any
more, and one left runs as an Auction answer. The `Deliver` variant stays until publish B.

On a split Realm, a bid or listing to a Realm Shard on the older Module refunds at once, and a newer
Realm Shard's answer to an older World Shard resends, with the transaction open and the Character
pinned, until that World Shard is published. Publish the Realm Shard and its World Shards together,
with the auction houses idle.

Publish B deletes the two outboxes and their four reducers, and needs `game_auction_retry` to hold
no `Deliver` row:

```sql
SELECT id, retry FROM game_auction_retry;
```

#### A stranded auction transaction

A World Shard's `game_auction_transaction` row holds a bid, a deposit or a listed Item until the
Realm Shard's answer lands. The answer resends until it lands and cannot be abandoned, and a request
that fails refunds, so a row stays open for good only when the Realm Shard lost its database while
an auction call to or from it was unsettled. The Character stays pinned: it cannot Transfer, change
maps across Shards or be deleted. Find such rows on the World Shard:

```sql
SELECT operation, guid, copper, outcome FROM game_auction_transaction;
```

A row with no outcome whose operation has no answer waiting on the Realm Shard (`SELECT id, call
FROM game_peer_call_retry` there, and `game_peer_call`) is stranded. No reducer settles it on an
Operator's word: the World Shard cannot know whether the bid or the Listing was committed. Restoring
the Realm Shard from a backup is no remedy, because it [breaks every delivery
stream](#restoring-a-shard-of-a-split-realm) of that Shard. Settle the Character by hand with a
reviewed migration.

A World Shard that logs "auction answer N lists a Listing its transaction did not ask for" or
"auction answer N quotes a cut its transaction did not ask for" received an answer that matches no
request of that transaction; check that operation on both Shards before settling it.

### Drunk value migration

`game_character` gains `drunk_value`, END-appended with default 0, and the private
`game_drunk_sobering` table starts empty. Spell effect 100 imports as `E_INEBRIATE`, so alcohol
makes no one drunk until a `spell` reimport. An older destination refuses the longer
`game_character` row, so update both Shards before moving active World Sessions.

### Dungeon run holder migration

`game_instance` gains `holder_guid`, END-appended with default 0, which means no handover gave the
run a holder, so every existing lease keeps its routing. Code that inserts a `GameInstance`, such as
a Package fixture, must set the field; Packages pin a Core revision that has it.

### Equipment display migration

`game_character` gains `hide_equipment_flags`, and `game_corpse` gains `guild_id`,
`hide_equipment_flags` and `worn_items`, END-appended with defaults that show everything. An older
destination refuses the longer `game_character` row, so update both Shards before you move a
Character. `migrate_character` takes a new last argument, `hide_equipment_flags`, so use the
Character Migration tool from the same revision as the Module.

### GM ticket migration

The private `game_gm_ticket` and `game_gm_ticket_system` tables are new and start empty. No column is
added and no table removed, so World Sessions stay connected. No import or repair is needed.
`game_gm_ticket` is Character-owned and goes into `TRANSFER_TABLES_OLD_BLOBS_MAY_LACK`, so a blob
from before the publish imports with no ticket. An older destination refuses a blob that names it, so
update every World Shard before moving active World Sessions.

### Gossip greeting migration

The public `game_gossip_greeting` and `game_gossip_menu_profile_greeting` tables start empty, so
every greeting stays the last unconditional text. Reimport the `gossip` family.

### Gossip option migration

The private `game_point_of_interest` and `game_gossip_option_detail` tables are new and start empty;
a new table disconnects no client. Reimport the `gossip` family, on each Shard of a split Realm;
until then no option marks the map and every Character reads the male label. No
`debug_repair_after_publish` is needed.

### Ground Area Aura migration

The private `game_ground_area_aura` and `game_ground_area_pass` tables start empty, and
`game_creature_defense.immune_to_area` is END-appended with default false. `game_ground_area` keeps
its columns; `school_mask`, `period_ms` and `next_tick_micros` are now unread. Then run
`debug_repair_after_publish`: it arms the Ground Area pass at its 100 ms interval and rewrites each
`E_PERSISTENT_AREA` (0x1B) effect row as an `A_PERIODIC_DAMAGE` Aura effect with a Ground Area
target ([Ground Areas](schema.md#ground-areas)). The Module reads an `E_PERSISTENT_AREA` row as the
repair would write it, so a damaging area works between the publish and the repair.

Reimport `spell` before play resumes; until then an effect 27 without periodic damage, such as
Hurricane's slow, Frost Trap Aura, Flare and Explosive Trap Effect, keeps the old shape. A Package
Delta emitted from an older Base Snapshot writes the old shape; emit it again from a Base Snapshot
of this revision. Reimport `creatures` to fill `immune_to_area`.

### Ground Area trigger and target position migration

No column changes, so the publish disconnects no client. The private `game_spell_target_position`
table starts empty. Reimport `spell` and `spellmeta` before play resumes: until the `spell`
reimport, the periodic trigger of Frost Trap Aura, Air Bubbles and Summoning Portal keeps its old
kind and the area gives no Aura for it, and Heated Ground keeps `T_GROUND_AREA_AT_CASTER`; until the
`spellmeta` reimport, a `T_GROUND_AREA_AT_TARGET_POSITION` area finds no position and lands on its
cast target or caster. No repair is needed.

### Group join reset migration

The private Character-owned `game_group_join_reset` table starts empty. A blob from an older source
lacks it, and the destination resets nothing on that import. An older destination refuses a blob
that names the table, so update every World Shard before moving active World Sessions.

### Creature combat leash migration

The new `game_creature_template.leash_range` column is appended with default 0. Reimport
`creatures` to apply the five template leashes in the patch-10 World. Until then those
creatures keep the ordinary pursuit rules. The reimport respawns creatures.

### Kill rewards and refused dungeon logins

Publish all Shards before resuming gameplay. The new `game_character_login_redirect` table
travels with a Character. A new destination treats its absence in an older blob as no redirect.
An older destination refuses the new manifest. Guard alerts and remote solo rewards use Peer
Calls 15 and 16. An older receiver cannot decode them.

Reimport the `creatures` family on every World Shard to load the creator-loot trait and the
END-appended `game_creature_template.xp_multiplier` column. Existing rows default to 1 and
retain their zero-XP trait. Damage counters start empty and the reimport respawns creatures.
Use the matching Character Migrator to send the expanded honor data.

### Honor migration

`game_character_honor` and `game_honor_damage` are new private Character-owned tables, and
`game_honor_roll_schedule` is a new private interval schedule. `game_creature_template` gains
`civilian` and `racial_leader`, END-appended with default false. The added columns disconnect every
client, so publish with gameplay closed. Then call `debug_repair_after_publish`, which arms the
honor roll; without it no day or week ever rolls.

Reimport the `creatures` family: until then no kill is a Dishonorable Kill and a leader's death pays
no honor. The Operator Content API does not carry the two template columns. A blob from a Shard
before the publish carries no honor, so update both Shards before you move a Character. For a split
Realm, upgrade all Shards before weekly maintenance. Keep the configured Worlds and their Peer
Calls in place until all Worlds have acknowledged payment. An abandoned call can leave the
[Honor](schema.md#honor-modulesrchonor) pass waiting and delay Transfers.

### Spell modifier mask migration

`game_spell_effect` and `game_aura` append `modifier_mask_high` with a zero default. Existing
rows keep their low mask. Reimport spells and run `debug_repair_after_publish` to refresh held
cast Auras. Saved Hunter pet Auras and untagged Character Transfer Aura rows from the previous
layout decode with a zero high word. An older destination refuses `game_aura@modifier-mask-1`,
so update both Shards before transferring Characters.

### Hunter pet Aura migration

The private Character-owned `game_hunter_pet_aura` table starts empty, so a pet dismissed before
the publish comes back without its Auras. It holds the Auras of a summoned pet too, under `pet_id` 0. An older Module left the Aura rows of each unit it
removed alive; `debug_repair_after_publish` sheds every Aura whose unit is neither a Character nor
in the world.

`game_hunter_pet_aura` keeps each saved Aura as a BSATN `Aura` row. Without a legacy decoder,
adding a column to `game_aura` makes a saved row from before that publish unreadable: the next build of its pet drops it
and logs a warning, so a dismissed Hunter pet comes back without that Aura. Name that loss in the
new column's migration section. The unit test `a_saved_aura_row_round_trips_every_aura_field` in
`module/src/creatures/hunter_pet_aura.rs` names every `Aura` field, so a new one fails to compile
there until you have read this.

An older destination refuses the new manifest before it applies any row, so update both Shards
before moving Hunters.

### Hunter pet presence migration

`game_hunter_pet` gains `presence`, `display_id`, `saved_health` and `saved_power`, END-appended
with default 0, so every existing row reads as dismissed with no saved model or vitals. Spell
effect 109 (Revive Pet) imports as `E_REVIVE_PET`; reimport the `spell` family straight after the
publish. An older destination refuses the `game_hunter_pet@presence-1` tag, so update both Shards
before moving Hunters.

### Hunter pet stable migration

`game_hunter_pet` gains `stable_slot`, END-appended with default 0, which means the Current Pet. The
private Character-owned `game_character_stable` table starts empty. A new tame takes its `pet_id`
from the GUID Range; existing pets keep the owner's guid. An older destination refuses the
`game_hunter_pet@stable-slot-1` tag and the new manifest, so update both Shards before moving
Hunters.

### Hunter trap migration

The private `game_hunter_trap` and `game_hunter_trap_schedule` tables start empty. Frost, Freezing,
Explosive and Immolation Trap place nothing until you reimport the `spell` family.

### DynamicObject AOI migration

`game_dynamic_object` has a map, Instance and `cell` index, and its `cell` default 0 is a valid
cell (see §1 item 2). `debug_backfill_cell_ids` restamps DynamicObjects and reconciles their AOI
Grants.

### Item set migration

`game_item_set_item` (Row Loader table of the `items` family) and `game_item_set_bonus` (of the
DBC pass) are new tables. No column is added and no table removed, so World Sessions stay
connected. Reimport the `items` family and run the DBC pass (`--dbc --taxi-mounts`, or a full
import); `--family dbc` does not load it. Until then no Item belongs to a set, no set bonus holds
and an item query names no set. A Character already wearing a set gets its bonuses at its next
equip change, Form change or world entry, or at once from `debug_repair_after_publish`. A client
that cached an Item before the reimport shows no set in that Item's tooltip until its item cache
is cleared.

### Item spell charge migration

`game_item_template` gains `spellcharges_1` to `spellcharges_5`, END-appended with default 0, and
the private Character-owned `game_item_spell_charges` table starts empty. Until the `items` reimport
no item cast uses up its item, so potions, food, bandages and scrolls last for ever; reimport before
players can reach the Realm. The Operator Content API and Package Deltas do not carry the columns.
An older destination refuses the new manifest, so update both Shards before moving active World
Sessions.

### Item use requirement migration

`game_item_template` gains `required_spell` and `required_honor_rank`, END-appended with default 0.
Until the `items` reimport no item asks for a spell or an honor rank; reimport before players can
reach the Realm. The Operator Content API and Package Deltas do not carry the columns.

### Item slot index migration

`game_item_instance` gains a `by_owner_slot` index, which SpacetimeDB builds during the publish
without disconnecting a client. Nothing more is needed.

### Judgement migration

Judgement casts the Judgement its Seal names, and the `spell` Import Family carries the link
([Seal Judgements](schema.md#seal-judgements)). The publish changes no schema. Until the `spell`
reimport, the Judgement of Command dummies stay `E_SCRIPTED`, so Judgement under Seal of Command ends
the Seal and deals nothing. Until the `spellmeta` reimport, `game_spell_chain` lacks the link from
Seal of Righteousness 20154 to 21084, so a Paladin keeps 20154 beside 21084, and Judgement under
20154 deals nothing and keeps the Seal. Reimport both Families with the publish. A Character
replaces 20154 at its next login after the reimport.

### Kill and spell reputation migration

`game_creature_onkill_reputation` (Row Loader table of the `globals` family) is a new private table.
No column is added and no table removed, so World Sessions stay connected, and
`debug_repair_after_publish` is not needed.

Reimport the `globals` and `spell` families. Until the `globals` reimport a kill changes no
reputation. Until the `spell` reimport the reputation spells do nothing and Cenarion Favor raises
nothing, because their old effect rows are scripted or inert.

### Reputation spillover migration

`game_reputation_spillover` (Row Loader table of the `globals` family) and `game_quest_no_spillover`
(`quests` family) are new private tables. No column is added and no table removed, so World Sessions
stay connected, and `debug_repair_after_publish` is not needed.

Reimport the `globals` and `quests` families. Until the `globals` reimport no reputation change
spills over; until the `quests` reimport a quest's rewards all spill over, including those whose
mask forbids it.

### Large bag migration

Bank bags append `game_item_instance.bank_position` with default zero. Check that previously
unused slots 63 through 68 are empty before upgrading. Upgrade receiving Shards before
resuming Transfers. The new transfer tag makes older receivers refuse the payload. A rollback
requires emptying all six bank bags, removing the bags and draining new-format Transfers first.
Keep the appended column when preparing a compatible rollback Module.

The 36-position layout keeps every existing address and adds slots 69 to 80 and 113 to 116 in
`game_item_instance` ([Bag content slots](schema.md#bag-content-slots)). Before upgrading, check
that these previously unused slots contain no rows. If any exist, reconcile them before publishing
so they cannot become contents of an unrelated bag. Vendor buyback rows are in a separate table
and need no changes.

Upgrade all Shards before allowing Transfers from an upgraded Shard. Older Modules can mistake
a bag holding only new positions for an empty bag and orphan the Items on removal. Before a
rollback, move those Items into supported positions on the upgraded Module and verify the new
slots are empty, including in pending Transfers. A rollback to an 18-position Module also
requires clearing slots 192 to 247.

### Melee swing check migration

`game_melee_attack` gains `swing_check_ms`, END-appended with default 0 (resolve on the next tick),
and a `by_swing_check` index; `game_character_regeneration` gains a `by_next_tick` index. No repair
or reimport is needed. `game_melee_attack` is public: a client that decodes its rows by position
sees one more column.

A test or script that forces a swing with `UPDATE game_melee_attack SET last_swing_ms = 1` must
also set `swing_check_ms = 0` and run `DELETE FROM game_swing_clock WHERE character_guid = <guid>`;
otherwise the swing waits. Durable tests call `Standalone::force_melee_swing`, which does both.
Stopping and starting an attack does not make a swing due: a test that attacks again after a stop
advances the virtual clock past the swing.

### Swing Clock migration

The private `game_swing_clock` table starts empty, so a Character may swing once early in the first
seconds after the publish. Character Transfer does not carry it.

### Swing interval migration

`game_melee_attack` gains `swing_interval_ms` and `offhand_swing_interval_ms`, `game_swing_clock`
gains `main_hand_interval_ms`, `off_hand_interval_ms` and `ranged_interval_ms`, and
`game_world_entity` gains `ranged_swing_time_ms`, each END-appended with default 0. The added
columns disconnect every client during the publish. A 0 interval waits the current one, so an
attack running across the publish swings as before until its next swing. `game_melee_attack` is
public: a client that decodes its rows by position sees two more columns.

Reimport `--family spell` so aura 140 and 141 take `SPEED_RANGED_SWING` and aura 9
`SPEED_EVERY_SWING`; until then ranged haste still slows or speeds melee and Auto Shot ignores it.
Then run `debug_repair_after_publish`, which recomputes each sheet and so fills
`ranged_swing_time_ms`; a Character entering the world gets it too.

### Leave world migration

`game_pending_spell_impact` gains a `by_caster` index, which SpacetimeDB builds in the publish. No
reimport or repair is needed.

### Lockpicking and gift wrap migration

`game_item_dynflags` (Character-owned) and `game_item_wrapper` (Row Loader table of the `items`
family) are new tables. No column is added and no table removed, so World Sessions stay connected,
and `debug_repair_after_publish` is not needed.

Reimport the `items` and `spell` families. Until then wrapping answers "item not found", and Pick
Lock and a skeleton key answer "bad targets" on every lockbox, because an old OPEN_LOCK effect names
no lock type.

`game_item_dynflags` goes into `TRANSFER_TABLES_OLD_BLOBS_MAY_LACK`. An older destination refuses a
blob that names it, so update every World Shard before moving active World Sessions.

### Spell tools, gift creators and remaining item loot

Reimport the `spell` family to populate `game_spell_tool`. Until then casts skip their tool
requirements. The new `game_item_template.wrapped_gift` column defaults to zero and keeps the
imported paper mapping. New Character Migrations reserve missing gift creator GUIDs in
`game_migration_gift_creator`. Previously migrated gifts with no creator stay unsigned.

Update all World Shards before transferring opened items. Older destinations refuse the
additional loot rows. Transfers already exported without those rows cannot recover them.

### Mail attachment GUIDs

Update all Shards of a split Realm together. Older Shards cannot decode the new
`IdentifiedParcel` variant of Peer Call kind 12 or import a Character carrying
`game_mail_item_guid` rows. Existing parcels and retry rows remain readable. Attachments
sent before the update have no recorded GUID and keep their previous collection behavior.

### Items in Listings and Mail

Update all Shards of a split Realm together. Older Shards cannot read the `ListItem` and
`ItemParcel` variants of Peer Calls 10 and 12 or import a Transfer with `game_detached_item`.
The new private table starts empty. Existing Listings retain their GUID and stored fields.
Existing Mail and queued requests remain readable. The update cannot recover a temporary
enchantment or a GUID already discarded before publication.

### Mail and Listing dynflags migration

`game_mail_dynflags` and `game_auction_dynflags` are new tables, so World Sessions stay connected.
No reimport or `debug_repair_after_publish` is needed.

Update every Shard of a split Realm together. An older Realm Shard or World Shard cannot read a
Mail Parcel or Listing request whose Item has dynflags: the call resends until that Shard is
published. An older destination refuses a Transfer whose Mail has them. A Character Migration plan
written before this release reads as nothing unlocked or wrapped.

### Party area Aura migration

The private `game_area_aura_source` and `game_area_aura_copy` tables start empty. Run
`debug_repair_after_publish`: it records every party and pet area Aura a unit holds as a source;
until then such an Aura stays on its caster alone. Reimport `spell` to set
`CAST_FLAG_PET_AREA_AURA` on the effect 119 spells; until then they spread to the owner's Subgroup
like a party Aura ([Area Auras](schema.md#area-auras)).

### Periodic tick wake migration

The scheduled `game_periodic_tick_schedule` table is new and starts empty; the publish disconnects
no client. A periodic Aura held at the publish ticks at the next Aura pass, up to a second late, and
that tick arms the wake. No reimport or repair is needed.

### Pet autocast migration

The private `game_pet_autocast` table starts empty; a pet that is out gets its row at the next
sense tick. Existing spell headers need a spell reimport for the
`CAST_FLAG_PET_COMBAT_BUFF` bit used by Tainted Blood and Sacrifice. This bit controls autocast
eligibility only. It does not implement the instakill effect.

### Pet guid migration

A Character's live pet now takes HIGHGUID_PET (`guid::character_pet`), as vmangos gives every pet;
it had its owner's guid under the unit high part. No table changes, so the publish disconnects no
client. Until `debug_repair_after_publish` runs, a pet that was out at the publish is not found as
its owner's pet: it takes no command, and logout leaves it in the world. The repair removes each
such pet as logout does and brings a Hunter pet out again at once under its new guid, with its
health and Auras. A summoned pet stays away until its owner summons it again.

### Pet learn migration

Spell effect 36 aimed at the caster's pet (implicit target 5: grimoires and the pet spells of Dash,
Dive and Prowl) imports as `E_SCRIPTED` with target `T_CASTER_PET` (8), a value only the importer
writes. Every other effect aimed at the pet that imports as `E_SCRIPTED` has the same pair, such as
Dark Pact, Demonic Sacrifice, Soul Link, Eyes of the Beast, Mana Funnel and the happiness drain of
Dismiss Pet. The pair with a trigger spell marks a pet learn. In Spell.dbc and the vmangos
`spell_template` rows up to build 5875, no such effect other than 36 has a trigger spell; the
proc-trigger Auras of Intimidation and Spirit Bond import as `A_PROC_TRIGGER`. A Package row that
adds a scripted effect aimed at the pet with a trigger spell is read as a pet learn. Trainers read
an `E_SCRIPTED` effect with a trigger spell as a learn effect only when its target is `T_SCRIPTED`
(rows imported before `E_LEARN_SPELL`) or `T_CASTER_PET`.

No vmangos trainer offers a pet-learn wrapper. A trainer row that offers one directly, such as one
a Package adds, is refused with `TrainerRefusal::Unavailable` and takes no money: vmangos casts a
wrapper whose SpellVisual is not 222 from the trainer NPC, which has no pet, so the cast fails.

### Pet owner Aura migration

`game_pet_owner_aura` gains a `by_spell` index, which the publish builds; clients stay connected
and no repair is needed. The `pets` import now keeps only rows whose owner spell has a dummy Aura
or effect; at the pinned World Source that is all 23, so no reimport is needed. A pet already out when its owner gains or loses an owner pet
Aura after the publish takes or loses that Aura at once; one out before keeps what it had until
its next build.

### Pet spell migration

`game_pet_bar`, `game_pet_create_spell` and `game_pet_level_stats` are new private tables. Import
the `pets` family after the publish ([data ingestion](data-ingestion.md#full-source-import)); until
then a pet knows no spell and a summoned pet keeps its template's level, health and mana.
`game_hunter_pet.saved_power` is retired. The first build of each pet after the publish deletes the
cooldowns under its owner's pet GUID. `import-world.sh` fails below 330 `game_pet_create_spell` rows
or 470 `game_pet_level_stats` rows ([floors](../importer/manifests/vmangos-floors.md)). A blob from
an older Shard has no bars, so each pet takes a new bar at its next build.

### Pet training migration

`game_pet_level_stats` gains `strength`, `agility`, `stamina`, `damage_min` and `damage_max`,
`game_creature_family` gains `skill_line` and `game_skill_ability` gains `training_points`, all
END-appended with zero defaults, so the publish disconnects every client; no repair is needed.
`game_pet_state`, `game_pet_teach_spell` and `game_pet_owner_aura` are new private tables. Reimport
`dbc`, `pets` and `spell` after the publish
([data ingestion](data-ingestion.md#full-source-import)): until then no spell costs training
points and no family passive applies, a pet's Strength, Agility and Stamina read 0, and Tame Beast
tames nothing. A blob from an older Shard has no `game_pet_state`, so each pet arrives Defensive.
The `migrate_character` argument's `hunter_pet` gains `spells`, `buttons`, `react_state`,
`untrain_cost` and `untrained_at_secs`, so use the Character Migration tool from the same revision
as the Module.

### PvP Flag persistence migration

`game_character` gains `pvp_flagged` and `pvp_desired`, END-appended with default false. An older
destination refuses the longer row, so update both Shards before you move a Character. The
`migrate_character` argument gains both fields, so use the Character Migration tool from the same
revision as the Module.

### Queued strike report migration

`game_spell_cast_event` and `game_spell_cast_event_live` gain `blocked_amount` and
`strike_swing_report`, END-appended with default 0. An SDK client that subscribes to
`game_spell_cast_event_live` needs regenerated bindings.

### Ranged impact report migration

`game_ranged_impact_schedule` gains `resisted`, `blocked` and `absorbed`, END-appended with default
0. The table is transient, so no repair or reimport is needed.

### Spell attributes migration

`game_spell.attributes_ex` is END-appended with default 0. Until a `spell` reimport no immunity
purges what it covers ([immunity purge](schema.md#immunity-purge)); reimport `spell` before play
resumes. A Package Delta written before this revision has no `attributes_ex`; emit it again from a
Base Snapshot of this revision, or set the field, before you apply it.

### Spell impact block migration

`game_pending_spell_impact`, `game_spell_impact_event` and `game_spell_impact_event_live` gain
`blocked`, END-appended with default 0. An SDK client that subscribes to
`game_spell_impact_event_live` needs regenerated bindings.

### Spell impact effects migration

`game_pending_spell_impact` gains `carries_damage` (default true), `effect_mask`, `level`,
`cast_target_guid` and `effect_0_points` to `effect_2_points` (default 0), END-appended. A
travelling spell launched before the update lands its damage alone. The table is private and
transient, so no repair or reimport is needed.

### Spell modifier charge migration

`game_pending_cast` gains `began_at_micros`, END-appended with default 0. A cast in flight at the
update spends no charged cast-time modifier. The table is private and transient, so no repair or
reimport is needed.

### Spell travel migration

`game_spell.speed_yps` is END-appended with default 0, which means no travel. Until a `spell`
reimport no spell travels; reimport `spell` before play resumes ([spell
travel](schema.md#spell-travel)). A Package Delta written before this revision has no `speed_yps`;
emit it again from a Base Snapshot of this revision, or set the field, before you apply it.

### Summoning ritual migration

The imported `game_gameobject_ritual` table and the private `game_summoning_ritual`,
`game_summoning_ritual_participant`, `game_summoning_ritual_schedule` and `game_summon_offer` tables
start empty. Ritual of Summoning places no portal until you reimport both the `spell` family and the
`gameobjects` family.

### Chance on Hit migration

`game_item_template.spellppmrate_1` through `spellppmrate_5` default to zero, and older spell rows
lack `CAST_FLAG_WEAPON_PROCS`. Reimport the `items` family with `--dbc` and the `spell` and
`spellmeta` families before play resumes. Until then every Chance on Hit rolls its spell's proc
chance on white swings only, combat-spell enchantments such as Crusader never roll, and Hand of
Justice, Ironfoe and Sword Specialization grant no extra attack. The new `game_extra_attack` table
starts empty.

### Passive creature combat migration

The private `game_creature_combat_grid` table starts empty; the next melee tick arms a grid check
for existing threat with no creature victim. No repair is needed.

### Equip spell migration

Before play resumes:

1. Publish the Module through a planned additive update.
2. Reimport `spell` (with `--dbc`) and `items` with the updated importer.
3. Call `debug_repair_after_publish` after the imports. A repair before the reimport is safe; call
   it again after.

The END-appended columns on `game_spell`, `game_spell_effect` (`equip_supported`),
`game_item_template` (the category overrides and `damage_school`, from the source `dmg_type1`),
`game_world_entity` (the `sheet_*` projections), `game_ranged_impact_schedule.school` and
`game_ground_area.effect_id` default to zero, false or -1 (equipment class, unrestricted). Until the
reimport, equipment effects stay inert, `A_MOD_SKILL` and the attack power percent Auras are not
imported, and party and pet area-aura origins are lost. [The equip aura support
audit](schema.md#equip-aura-support) lists the admitted and inert types.

The repair rebuilds stale equipment Auras and compares every cast Aura with its imported
definition, offline and permanent rows included. It keeps cast magnitudes, stacks, application
times and remaining durations, apart from a one-time percentage unit conversion, and repeating it
changes nothing. It also adds the combat skill rows an existing Character knows through a spell but
never stored, at the level cap. A stored skill value of 5 cannot tell old initialization from earned
progress, so existing Characters keep it.

`sheet_ap_base` and `sheet_ranged_ap` keep their `u32` type and hold the bits of the signed base, so
SQL shows a negative base as a large number and the wire reads it as `i32`.

`game_item_aura` and `game_item_aura_expiry` start empty; derived equip Auras do not cross
Transfer, and world entry rebuilds them. Transfer now carries `game_spell_cd`; an older destination
refuses the new manifest, so update both Shards before an active World Session crosses them, and
keep a refused source Transfer until both ends can import it. Older Package Deltas default to inert
equip effects; an author must supply a supported claim.

### Regeneration migration

Reimport `spell`, then call `debug_repair_after_publish` before play resumes, so cast and equip
Auras use the MP5 and HP5 kinds and obsolete periodic energize and heal ticks stop. The private
`game_character_regeneration` table starts empty and needs no backfill. Older Transfer blobs carry
no regeneration row.

### Temporary enchantment migration

Effect 54 imports as `E_ENCHANT_ITEM_TEMPORARY`. Until you reimport the `spell` family, poisons,
sharpening stones, weapon oils and shaman weapon spells put nothing on the weapon. Poisons need a
`spellmeta` reimport for charges, and a poison proc needs an `items` reimport with `--dbc`. The new
`game_temporary_enchantment` table starts empty.

### White melee catalogue migration

`game_crit_per_agility` and `game_creature_defense` start empty. Reimport the `globals` and
`creatures` families before play resumes. `debug_repair_after_publish` seeds warrior levels 1 and
60 only on a Shard that never imported `globals`; missing crit rates use the previous crit
calculation, with one warning per Shard.

Reimport `globals` for the class and level dodge rates in `game_dodge_per_agility`. Curated seeds
provide the same two warrior levels as crit. Missing rows retain the previous dodge formula.
Reimport `spell` to identify learned Parry and Block effects.
Until then Characters cannot parry or block. Reimport `creatures` for ALWAYS_CRUSH and respawn
affected creatures to copy the trait onto their unit rows.

### Starting stack migration

`game_start_item.count` defaults to one. Until you reimport the `globals` family, a new Character
starts with one of each item; reimport it before new Characters are created.

### Warrior stance migration

Warrior stances are Forms: `A_SHAPESHIFT` Auras built from the public `game_form`,
`game_form_spell` and `game_spell_form` tables, which start empty. While `game_form` is empty,
warriors behave as before Forms. An older destination Module keeps an `A_SHAPESHIFT` Aura as an
inert Aura. Before play resumes:

1. Publish the Module through a planned additive update.
2. Call `debug_repair_after_publish`. It fills `game_spell_form` from each spell's `form_mask` and
   `form_exclude` where the spell has no rows.
3. Reimport `spell` with `--dbc`.
4. Call `debug_repair_after_publish` again. Each online warrior with no stance Aura gets the stance
   its client form byte shows, or Battle Stance, with that stance's passives.

### Druid form migration

Bear, Dire Bear and Cat Form are Forms 5, 8 and 1. `game_form` gains `natural_attack_ms`,
`attack_power_from_agility`, `clears_snares` and `entry_chance_spell`, END-appended with defaults;
a Package Delta written before this revision omits them. `WorldEntity.stance` stays a column, but
nothing reads it. Until the reimport no druid can enter a feral form. Before play resumes:

1. Publish the Module through a planned additive update.
2. Reimport `spell` with `--dbc`.
3. Call `debug_repair_after_publish`. Each online druid whose client form byte shows 1, 5 or 8 and
   who holds no shapeshift Aura gets that Form's Aura and passives, and every held Furor Aura is
   rewritten to `A_FORM_ENTRY_CHANCE`.

A druid whose Auras change between the reimport and the repair drops to caster form.

### Remaining form migration

Travel Form, Aquatic Form, Ghost Wolf, Shadowform, Stealth and Moonkin Form are Forms 3, 4, 16, 28,
30 and 31. `game_form` gains `blocks_mounting`, END-appended with default false. Until the reimport
no unit enters these Forms, and the Stealth openers stay refused. Before play resumes:

1. Publish the Module through a planned additive update.
2. Reimport `spell` with `--dbc`.
3. Call `debug_repair_after_publish`. It first ends Stealth remnants (the Auras of a stealth spell
   whose unit no longer holds its `A_STEALTH` Aura), which would otherwise put a rogue in Form 30
   without stealth, then rewrites held Auras of these spells to `A_SHAPESHIFT` and projects each
   online Character. Creatures are not projected: a creature already in Stealth keeps form byte 0
   until it stealths again or respawns.

### Reputation flag migration

`game_faction` gains `reputation_flags_1` to `reputation_flags_4`, END-appended with default 0.
Until a `dbc` reimport the login faction list marks no faction visible, hidden or peace forced, and
any faction can be set at war; reimport the `dbc` family straight after the publish. A row written
before the publish of a faction that defaults to at war, at a rank above Hostile, reads as not at
war.

### Interrupt flags migration

`game_spell.interrupt_flags`, `channel_interrupt_flags` and `prevention_type` are END-appended with
defaults 2, 4 and 1, which keep the interrupt behaviour from before the columns, and the private
`game_channel_delay` table starts empty. Reimport `spell` before play resumes. A Package Delta
written before this revision takes the defaults; emit it again from a Base Snapshot of this
revision, or set the fields, before you apply it.

### Global cooldown category migration

`game_spell.gcd_category` is END-appended with default 0, and the public `game_global_cooldown`
table replaces `game_spell_cooldown`, which was later removed. Until a `spell` reimport with
`--dbc` every spell shares one global cooldown; reimport before play resumes. A Package Delta
written before this revision puts its new spells in category 0; emit it again from a Base Snapshot
of this revision, or set `gcd_category`, before you apply it.

### Damage reaction migration

`game_pending_cast` gains `cast_time_ms`, END-appended with default 0, which caps no pushback. Reimport
`spell` straight after the publish, then call `debug_repair_after_publish`, so Concentration Aura,
Barkskin and the other `SPELL_AURA_RESIST_PUSHBACK` Auras give their chance to resist a pushback.

### Area target cap migration

`game_spell.max_affected_targets` is END-appended with default 0, which means no cap. Until a
`spell` reimport, party and raid spells help every friendly unit in their radius and no
MaxAffectedTargets cap applies; reimport `spell` before play resumes. A Package Delta written before
this revision has no cap; emit it again from a Base Snapshot of this revision, or set the field,
before you apply it.

### Melee reach migration

The new `game_display_combat_reach` table starts empty, so every unit keeps the default 1.5 yd
combat reach. Reimport the `creatures` family with `--dbc` before play resumes.

### Reserve Pool migration

`game_world_entity` gains `reserve_power_type` (default 255, "no Reserve Pool", not a power type),
`reserve_power` and `reserve_max_power` (default 0), END-appended. No repair or reimport is needed.
A Package Form whose `power_type` is above 4 is refused at apply; an already applied one keeps the
unit's pool and logs a warning on entry.

### Creature mechanic immunity migration

`game_creature_template` gains `mechanic_immune_mask`, END-appended with default 0 (no immunity).
Reimport the `creatures` family to fill it. The Operator Content API does not carry it.

### Follow-up Cast migration

`game_spell_follow_up` starts empty, so no spell makes a Follow-up Cast. Reimport the `spell`
family to fill it; until then Forbearance and Weakened Soul are not applied.

### Form model migration

`game_form` gains `alliance_display_id` and `horde_display_id` (default 0) and `display_scale`
(default 1), END-appended; model 0 keeps the unit's own model. Before play resumes, publish,
reimport `spell` with `--dbc`, then call `debug_repair_after_publish` to project each online
Character.

### Form passive condition migration

`game_form_spell` gains `required_spell` and `amount_spell`, END-appended with default 0 (no
condition). Before play resumes, publish, reimport `spell` with `--dbc` for Leader of the Pack and
Heart of the Wild, then call `debug_repair_after_publish` to project each online Character.

### Form pool persistence migration

`game_character` gains `form_power`, END-appended with default 0, so the publish disconnects every
client. A Character that logged out in a Form before the publish enters with that Form's pool empty
once. An older destination refuses the longer row, so publish every World Shard before Transfers
resume. No repair or reimport is needed.

### Cast item migration

`game_pending_cast` gains `cast_item_guid`, END-appended with default 0, which means no cast item.
A timed Item cast in flight at the publish already used up its Item at start. No repair or reimport
is needed.

### Taxi team mount migration

`game_taxi_node` gains `own_mount_horde` and `own_mount_alliance`, END-appended with default true.
Reimport the `dbc` family straight after the publish.

### Taxi network migration

`game_taxi_node` gains `in_taxi_network`, END-appended with default true. Reimport the `dbc` family
straight after the publish; until then a flight master's lookup can land on a node that only spell
paths leave.

### Taxi route clock migration

`game_taxi_flight_schedule` keeps its columns. Each firing rewrites its row with a new interval,
the wait to the next due tick.

The row stays an interval because SpacetimeDB 2.14 deletes a fired one-shot row even when the
reducer traps, which would leave the flyer hanging in the air until it logs in again. A trapped
firing rolls back its rewrite, so the interval row keeps its old wait and fires again after it. A
rewritten row has a new hash, so the scheduler queues only the new wait. An unpatched Host queues
the new wait during the call, and a rollback then stops the timer.
[`timer-rollback.patch`](../native-host/timer-rollback.patch) queues it only if the call commits.

### Trainer learn target migration

No schema changes, so the publish disconnects no client and no Import Family needs a reimport. An
older Module taught only the first spell of a two-learn offer (Judgement, Goblin Mortar), and the
offer then reads as known. Call `debug_repair_after_publish` on every World Shard: it teaches each
holder of a first learn target the others. Until then such a Paladin cannot buy Seal of
Righteousness rank 2.

### Trainer specialization and rank migration

Reimport `trainers` after publishing to populate the new private `game_trainer_prerequisite` table.
Until then profession trainers admit learners without their specialization. Reimport `spellmeta`
to remove derived ranks for obsolete forward targets that have no SkillLineAbility row.
Class trainers with class zero no longer serve any playable class.

### Trainer race migration

`game_trainer_race` (Row Loader table of the `trainers` family) is a new private table. No column is
added and no table removed, so World Sessions stay connected, and `debug_repair_after_publish` is
not needed. Reimport the `trainers` family; until then every mount trainer serves every race. A
Character without Riding that holds an old racial line or a class mount spell gets Riding at its
next login, with no reimport.

### Trainer skill requirement migration

`game_trainer_spell` gains `required_skill` and `required_skill_value`, END-appended with default
0. Reimport the `trainers` family straight after the publish; until then a Character can buy any
rank or recipe its level allows.

### Disabled quest starters and breadcrumb targets

`game_quest_acceptance` gains a trailing `disabled` column with default `false`. Reimport the
`quests` family after publish to load disabled item starters and breadcrumb targets outside
the giver catalogue. Older imports omit those templates and links.

### Quest acceptance migration

The private `game_quest_acceptance` table is new and starts empty; a new table disconnects no
client. It holds each quest's auto-complete mark, start spell and breadcrumb target. Reimport the
`quests` family straight after the publish; until then no quest is auto-complete, casts a start
spell or is a breadcrumb. No `debug_repair_after_publish` is needed.

### Elemental totem migration

`game_creature_ai_summon_expiry` gains `totem_slot` at the end with default `None`. Existing summons
keep their expiry rules. The new column disconnects clients during publish. For a scoped world,
reimport `--family creatures` with its `--world-profile` to include totem templates without world
spawns. On every world, reimport `--family spell` to replace the scripted rows for effects 87
through 90.

### Quest and gossip script migration

The private `game_quest_script` and `game_gossip_script` tables start empty.
`game_creature_ai_summon_expiry` gains `despawn`, END-appended with default `TimedOrCorpse`. The
[relay definition migration](#relay-definition-migration) stores `Move`, `Summon` and
`TurnToTarget` in the new column. The added columns disconnect every client, so publish as
a planned update with gameplay closed. The publish deletes no data.

Reimport with one command: `--family creature-ai` with the updated importer, the Realm's
`--world-profile`, and `--packages` as for a `quests` or `gossip` import. It writes the `quests` and
`gossip` families in the same run and replays their Package Deltas, so the Relay Definitions, the
quest event requirements and the rows that start the scripts arrive together. The run is not one
transaction: if it fails part-way, rerun it. A `quests` or `gossip` import alone writes no event
requirement. A split Realm reimports on each Shard. See [script
tables](data-ingestion.md#script-tables).

### Quest availability migration

The private `game_quest_availability` and `game_quest_prerequisite` tables start empty. Reimport the
`quests` family straight after the publish; until then no quest has an exclusive group, a maximum
level or an extra predecessor.

### Quest chain index migration

`game_quest_template` gains a `by_next_quest` index, which SpacetimeDB builds in the publish. No
reimport or repair is needed.

### Quest deadline index migration

`game_character_quest` gains a `by_active_deadline` index, which SpacetimeDB builds in the publish
from the stored rows. No backfill or repair is needed.

### Quest requirement migration

`game_quest_template` gains `required_skill`, `required_skill_value`, `required_min_rep_faction`,
`required_min_rep_value`, `required_max_rep_faction` and `required_max_rep_value`, END-appended
with default 0. Reimport the `quests` family straight after the publish.

### Quest retake migration

The private Character-owned `game_character_quest_retake` table starts empty and needs no backfill.
An older destination refuses the new manifest, so update both Shards before moving active World
Sessions.

### Quest share migration

The private `game_quest_share` table starts empty. A push needs the shareable bit in
`game_quest_flags`, which the quest import fills, so sharing works only on a Realm whose quests
were imported on or after 2026-11-04 (#977). A Package quest is shareable when its Package Delta
claims a `game_quest_flags` row with the shareable bit.

### Quest reward migration

`game_quest_template` gains `required_money` and `rew_rep_faction_3`, `rew_rep_value_3` through
`rew_rep_faction_5`, `rew_rep_value_5`, END-appended with default 0. Reimport the `quests` family
straight after the publish. A quest whose `reward_xp` is 0 now grants no XP, so a Package Delta that
relied on the level-based fallback must set `reward_xp`.

### Quest reward spell migration

`game_quest_template` gains `reward_spell` and `reward_spell_cast`, END-appended with default 0, and
`game_quest_reward_spell` was later removed. Spell effect 36 imports as `E_LEARN_SPELL`.
Reimport the `spell` and `quests` families straight after the publish; until then no quest teaches
a spell.

### Raid lockout migration

`game_raid_lockout`, `game_instance_save` and the `game_raid_reset_schedule` interval schedule are
new private tables; `debug_repair_after_publish` arms one schedule row per raid map. Reimport the
`creatures` family straight after the publish; until then no boss carries `LOCKS_RAID` and no raid
run saves. Entry now follows each map's `player_limit` instead of Group size, so the 10-player
dungeons admit ten. `game_raid_lockout` travels with Transfer and is in
`TRANSFER_TABLES_OLD_BLOBS_MAY_LACK`, so a Transfer from a Shard not yet upgraded, or a blob saved
before the publish, arrives without lockouts instead of failing with a manifest mismatch.

### Repair cost migration

`game_durability_cost` and `game_durability_quality` are new private tables. Reimport the `dbc`
family straight after the publish; until then a repair request repairs nothing and a damaged item
cannot be sold.

### Script summon type migration

The stored `SummonDespawn` gains `AtDeath`, `CorpseTimed`, `WithCorpse`, `Manual` and `TimedDeath`,
and `CreatureInstruction` gains `RuledSummon` and `RuledSpawnAtActor`, all after the existing
variants and without changing either type's size. The publish deletes no data, disconnects no client
and needs no `debug_repair_after_publish`.

Reimport with `--family creature-ai`, the Realm's `--world-profile` and the updated importer, as for
the [quest and gossip script migration](#quest-and-gossip-script-migration), on each Shard of a
split Realm. Until then an EventAI summon leaves at death as before and the newly translated scripts
stay out. A Module older than the importer refuses the new definitions.

### Relay definition migration

The `steps` column of `game_creature_ai_relay_definition` keeps the layout from `e5eeac35`.
Existing rows default to `None` in the appended `steps_bsatn_v1` column and remain executable
without a backfill. New imports store the complete BSATN step vector in that column and leave
`steps` empty. Runs retain their definition ID, catalogue version and next step across reimports.
Keep the v1 variant order and payload layouts stable, including nested types. A change to an
existing tag or payload needs a versioned decoder for retained definitions.

A Shard published with the larger typed `steps` layout (including `050634d2d`) needs a separate
reviewed migration. SpacetimeDB cannot shrink those nested enums on publish, even after a
reimport. Check the installed revision before upgrading.

### EventAI forced cast migration

`CreatureInstruction` gains `ForcedCast` after the existing variants with an existing payload.
New relay definitions encode `ForcedCastWithOptions` in `steps_bsatn_v1`.

Reimport with `--family creature-ai`, the Realm's `--world-profile` and the updated importer on each
Shard of a split Realm. Until then every stored EventAI and Relay cast is unforced, so it makes the
`Creature::TryToCast` checks, and the casts with `CF_FORCE_CAST` stay out. Run the importer and the
Module from the same revision: the importer writes a 13-field `cast` and a 6-field `cast-options`
step. An older Module refuses them, and this Module refuses an older importer's 12-field and 5-field
steps, so the whole import fails.

### Taxi multi-hop migration

`game_active_taxi_flight` gains `current_leg_index`, END-appended with default 0, and the private
`game_taxi_flight_leg` table is new. A flight already in the air flies as a one-leg route. No repair
is needed.

### Taxi fare modifier migration

`game_active_taxi_flight` gains `fare_modifier`, END-appended with default 1.0, so a flight already in
the air pays its later legs at full fare. The added column disconnects every connected client at the
publish. No repair or reimport is needed.

### PvP Flag migration

`game_pvp_flag_timer` is a new private one-shot schedule. A Character online at the publish carries
no PvP Flag until it toggles PvP, moves in a PvP-enforced zone or joins PvP combat. No repair or
reimport is needed.

### PvP countdown pause migration

The private `game_pvp_countdown_pause` table is new, and the Transfer manifest names it. A World
Shard on an older Module refuses such a Transfer, so publish every World Shard before Transfers
resume. Reimport the `creatures` family so templates with vmangos `xp_multiplier` 0 carry their
trait; until then they give kill experience, and such a civilian is a Dishonorable Kill only when
grey. No repair is needed.

### Spell threat migration

The private `game_spell_threat` table starts empty. Until you reimport the `spellmeta` family, no
spell adds flat threat and every multiplier is 1.

### Spell cone migration

No column changes, so the publish disconnects no client. The private `game_spell_cone` table starts
empty. Reimport `spell` and then `spellmeta` before play resumes: until the `spell` reimport, a cone
(targets 24 and 54) and an enemy area around the caster (target 36) keep `T_SCRIPTED` and land as
they did before; until the `spellmeta` reimport, every cone is 60 degrees wide, none points behind
and no Shadow Bolt Whirl turns. No repair is needed.

### Spellbook successor migration

No column changes, so the publish disconnects no client. The private `game_spell_book_successor`
table starts empty. Reimport `spellmeta` before play resumes. Until then no earlier rank counts as
superseded, and Seal of Righteousness 21084 keeps the `prev_spell` of 20154 that an older import
wrote, so trainers and profile spells require 20154 before 21084. No repair is needed: a Character
that holds both ranks stops listing the earlier one at its next login, and its buttons on it move
then. The table holds no Character rows, so a Transfer and a Character Migration need nothing.

### Native Relay events

Combat, spell cast, spell impact, Speech and emote notifications use SpacetimeDB event tables, each
named with the `_live` suffix, such as `game_combat_event_live`.

Event tables reach connected subscribers without initial replay, cached rows or update and delete
callbacks, and events emitted during a Transport Loss are not replayed. Durable tests observe
notifications through subscriptions opened before the action; a SQL read after the action sees an
empty event table.

### Loot stack range migration

`game_creature_loot`, `game_pickpocket_loot`, `game_gameobject_loot`, `game_skinning_loot` and
`game_fishing_loot` gain `min_count`, END-appended with default 0, which keeps the stack fixed at
`count`. Reimport the `items` and `loot` families after the publish.

### Wielded loot migration

`game_creature_wielded_loot` is a new private table, so the publish disconnects no client and needs
no `debug_repair_after_publish`. Reimport the `creatures` family to give the 38 CAN_WIELD_LOOT
templates the `WIELDS_LOOT` trait; until then no template carries it. A creature takes the trait as
it next spawns.

### World Session end migration

A split Realm adds the `idc_end_world_session` reducer, the `game_world_session_end` outbox, the
`game_world_session_end_retry` schedule and, on the Realm Shard, the private scheduled
`game_world_session_owed_end` table. Arrival stamps (#1286) END-append `arrival` to
`game_native_away` and `arrival` and `sent` to `game_world_session_owed_end`, all defaulting to 0,
and add the private `game_native_handed_off` table.

Publish the World Shards before the Realm Shard. Until the second publish:

- World Shards first: the Realm Shard on the previous Module ends an owed end on any Ok answer,
  late or not, and a stale away record that names a World Shard on this Module makes a waiting
  ticket wait the full 90-second bound.
- Realm Shard first: World Shards on the previous Module refuse the new call, so a newer connection
  waits the full 90-second bound, and they still report a connection they hold nothing of; a late
  report can end the owed end and the away record of a World Session that came back to that World
  Shard.

### World Session proof migration

`game_native_world_connection` gains `proven`, END-appended with default `None`. The added column
disconnects every client and so closes every World Session, so no World Session survives the
publish holding `None`. Publish as a planned update with gameplay closed; the Host and the Module
may be published in either order.

### Away revocation check migration

The Realm Shard gains the private scheduled `game_away_revocation_check` table. Call
`debug_repair_after_publish` on the Realm Shard, which starts the check while a World Session is
away. The publish order does not matter.

### Movement height check migration

`game_config` gains `movement_height_checks_enabled`, END-appended with default false. The Flight
and Under-world movement violations stay off until an Operator turns the Gate on after a live
measurement ([vmap rollout](operations/vmap-rollout.md#movement-height-checks)).

### Superseded vmap generations

A Shard that re-imported a map N times before this change holds N superseded vmap generations in
full. Publish the Module before the next `--apply` import, which clears them: the importer calls
`remove_discarded_vmap_generation`, which an older Module lacks ([superseded
generations](operations/vmap-rollout.md#superseded-generations)).

### Unit row index migration

`game_world_entity` loses its `by_map`, `by_grid`, `by_cell_entry` and `by_regeneration_type`
indexes; readers use `by_cell`. The playerbots and dungeons Packages read `by_cell` from the same
release, so apply them with this Module.

### Talent reset price migration

`game_character` gains `last_respec_secs` at the end with default 0. Existing Characters and older
transfer rows keep their current reset price until the next paid reset supplies a date. After that,
`respec_count` stores the price multiplier, capped at 10 and reduced when the price is requested.

### Hidden energy on character migration

Use the matching Migrator and Module. The `migrate_character` argument now includes
`hidden_energy` from `characters.power4`. Older plans without that field assume full
hidden energy. Regenerate the plan from the source to preserve a partial or empty pool.
Existing LyraCore saves retain their stored value.

### Level played time migration

`game_character` gains `level_played_start_secs`, END-appended with default 0. `/played` reports an
existing Character's level time as its total until its next level up. `migrate_character` gains
`played_level_secs`, so use the Migrator of the same release.

### GM survey migration

The private `game_gm_survey` table is new and starts empty, so World Sessions stay connected. No
import or repair is needed.

### Percent tick, action interrupt, teleport and Ground Area visit migration

The private `game_ground_area_visit` table is new and starts empty; a new table disconnects no
client. An area placed before the publish visits each unit inside at its first pass after it.
Reimport the `spell` family. Until then food and drink Auras (Spell.dbc aura 20 and 21) keep their
`A_MOD_HEALTH_POWER` rows and restore nothing, aura 62 stays inert, and `game_spell.aura_interrupt`
lacks bits 8 to 11, so no cast ends Prowl, Shadowmeld, Vanish, Feign Death or World Enlarger and
no hostile spell ends an Aura that a hostile action cancels. Teleport spells such as the Mage
Teleports keep their `E_SCRIPTED` effect and move no one until the reimport gives them
`E_TELEPORT_UNITS`.

### Profession skill effect reimport

Spell.dbc effect 118 now imports as `E_SKILL` (0x39), where it imported as `E_SCRIPTED`. Until a
`spell` reimport, learning a profession rank spell outside a trainer, such as through a quest reward
or a debug learn, gives no skill and teaches none of its spells. A trainer purchase is unaffected. No
table changes, so World Sessions stay connected.

## 2. Tooling gotchas

- **`spacetime sql`:** no `ORDER BY`, no `IN` or subqueries, no `Timestamp` or `Identity`
  literal. On 2.5 a range filter on a single column could wrongly return 0 rows; use a histogram
  or `COUNT`. To load a `Timestamp` column, go through a reducer that stamps `ctx.timestamp`.
- **A raw SQL edit of a unit, a leg or an Aura shows at the next move of a player or the unit.** The
  Module holds what a sight check asks of the units near players (`module/src/aoi/held.rs`). After an
  SQL edit the Native Host calls `lyracore_forget` in the Module before the next reducer, and the
  Module reads the rows again. The upstream SpacetimeDB server does not do this, so a Module on it
  holds nothing between two calls.
- **A raw SQL edit of a position moves only the position.** `cell` in `game_world_entity` and in
  `game_aoi_viewer` keeps its old value, so players can keep seeing the unit at its old place. Move a
  Character with `debug_teleport`.
- **Update the Native Host first, or together with the Module.** An older Host does not call
  `lyracore_forget`. Sight then stays correct but costs more CPU, and each Shard Start logs a warning.
  A SQL edit of a waypoint or of a quest's `reward_spell_cast` can wait for the next restart. This also happens when only the Host goes back to an older version. An older Module
  runs unchanged on a newer Host.
- **`spacetime sql` prints whole floats without a decimal point.** A regex that reads a coordinate
  back needs `-?[0-9]+(\.[0-9]+)?`, or a Character parked at exactly `x=-8890.0` fails every
  "did it arrive" poll.
- **`spacetime call` u64 arguments:** shell-quote the decimal argument to keep it intact. Inside
  structured arguments, keep u64 fields as JSON numbers, for example
  `'{"guid":9007199254740993,"ownership":null}'`. JSON strings in those fields are refused. The
  CLI forwards numeric argument text unchanged (read at 2.7.1); avoid float-based intermediates
  when you build it. See the [argument
  assembly](https://github.com/clockworklabs/SpacetimeDB/blob/v2.7.1/crates/cli/src/subcommands/call.rs#L111-L130)
  and [HTTP
  body](https://github.com/clockworklabs/SpacetimeDB/blob/v2.7.1/crates/cli/src/api.rs#L69-L76).
- **A bare `spacetime publish` drops the debug tables.** `lyracore publish` builds with
  `--features=debug_reducers`, passes `--yes`, runs preflight first and refuses `-c`. A bare
  `spacetime publish` omits the feature, so its plan drops the feature-gated tables. Accepting that
  plan drops the empty ones and aborts if one holds a row (see [Removing a table](#removing-a-table)).
- **`#[default(0)]` on a u64 breaks only at deploy** ("data too short for u64: Expected 8, given
  4"), and no unit test sees it. Write `#[default(0u64)]`. `./lyracore preflight` checks every
  `#[default(...)]` encoding offline; run it before every publish.
- **`game_package_import` is private.** Read it as the Operator with an equality filter on `family`.
  Use `spacetime sql` for manual reads. `packages watch` uses the same SQL endpoint over loopback.
  Only Package application and import should change it. Never write it by hand.
  `apply` can publish the Module; see [Applying packages](../packages/README.md#applying-packages)
  for when. Its confirmation covers the Realm changes; `--check` prepares locally without Realm
  writes. An empty Package Delta payload is not "unknown". It means "no Package claims this family"
  and clears the Package spell range.
- **`auto_inc` sequences sit behind explicitly numbered imported rows.** A content import writes
  quest, vendor, trainer and creature-loot rows with explicit ids and does not advance the
  sequence. A later `id: 0` insert from a reducer, or SQL `VALUES (0, …)`, then allocates a
  colliding id. Reducers panic with errno-12 and roll back the whole transaction (a seed that
  "does nothing" is usually this), and SQL inserts fail silently. Fixture and scenario rows use
  fixed reserved ids in the decimal 5,090,000–5,099,999 range (`509_0000`–`509_9999` in Rust)
  with a delete first. `SpellEffect.id` is the same class: it is the deterministic key
  `(spell_id << 2) | index`, so never plain-insert one the importer may also write. Use the
  fixtures' `upsert_effect`.
- **In an imported world, low ids are not yours.** Deleting and reinserting faction-template rows
  14 and 1 breaks the imported Monster and Player templates until the next import. Item entries 50
  and 52 are real imported items. Reputation on a real faction imported without a reputation bar
  does nothing. All fixture data lives at reserved ids (509xxxx items and factions, 50900 quests,
  5090x faction templates), and staging helpers do nothing when the real rows exist. Teardown
  assertions compare against a count taken before the test, never against zero.
- **Probe line of sight before you park a test fixture.** Melee swings gate on `has_los`, which
  uses the exact vmap ray when `game_config.vmap_enabled` is on, and the rasterized nav obstacle
  grid when it is off. A spot that looks open can sit inside geometry, and then the fight stalls
  with an armed row, `last_swing_ms=0` and no error. Probe the ray that will gate it:
  `debug_vmap_ray <map> <x0> <y0> <z0> <x1> <y1> <z1>` on a vmap-enabled map (require
  `los=None`), or `debug_nav_leg <map> <x> <y> <x2> <y2>` on a grid-only one (require
  `has_los=true`). A stationary automated client only reaches the 5-yard standstill melee range,
  so put fight fixtures at 4 yards or less unless the client walks in. A level-1 Character in an
  imported world is a valid aggro target for nearby spawns, so disposable test Characters default
  to level 5.
- **gtker vanilla has known wire gaps:** the update-mask wall, the loot-item codec and the
  faction-standing width. If a packet decodes correctly but the real client misbehaves, suspect a
  gap between gtker and the real client before your own logic.
- **A headless protocol client shares gtker's reader.** It confirms that the server sent the right
  packet and nothing more. It cannot reproduce a client crash or lock-up. That class of bug needs
  a real 5875 client and a person watching it.

## 3. Operating SpacetimeDB

Deployment, backup, restart and verification steps are in
[the native operations guide](native-operations.md). This section covers the node underneath.

### Supervise the node

`deploy/systemd/spacetimedb-standalone.service` is the committed unit for a supervised node. It
waits thirty seconds between restart attempts and allows five starts in five minutes. It gives
every start `524288` file descriptors and appends stderr to
`/var/log/lyracore/spacetimedb-standalone.log`. The unit starts the binary at
`/opt/lyracore/spacetimedb/spacetimedb-standalone` and sets no `LYRACORE_NATIVE_*` variables, so it
opens no WoW listeners. A Native Host service needs the Native Host executable, those
variables and `LYRACORE_RULES_DIR`; use this unit's restart, descriptor and log settings as its base.
After you repair a start-limit failure, run `systemctl reset-failed` on the unit before you start it again.

The service account `lyracore` owns the data and log directories, so the data survives an
executable upgrade and a crash:

```bash
sudo useradd --system --home-dir /var/lib/lyracore --shell /usr/sbin/nologin lyracore  # once
sudo install -d -o lyracore -g lyracore /opt/lyracore/spacetimedb /var/lib/lyracore/spacetimedb /var/log/lyracore
sudo install -o lyracore -g lyracore -m 0755 /path/to/spacetimedb-standalone /opt/lyracore/spacetimedb/spacetimedb-standalone
sudo install -o root -g root -m 0644 deploy/systemd/spacetimedb-standalone.service /etc/systemd/system/spacetimedb-standalone.service
sudo systemctl daemon-reload
sudo systemctl enable --now spacetimedb-standalone
```

`lyracore-ops service reconcile`, from the `lyracore-cli` repository, runs the last three commands,
restarts the unit and reads back `ActiveState`, `LimitNOFILE` and `StandardError` against the
tracked unit. It never creates the service account, the directories or the binary. Its
[Host operations](https://github.com/LyraCoreProject/lyracore-cli/blob/main/docs/operations.md)
page has the full plan.

Inspect the service and its stderr log with:

```bash
sudo systemctl status spacetimedb-standalone
sudo journalctl -u spacetimedb-standalone --no-pager -n 100
sudo tail -n 100 /var/log/lyracore/spacetimedb-standalone.log
```

`lyracore` commands that use the Realm, such as `sql`, `account` and `import`, refuse a node that runs as
another user, and this unit runs as `lyracore`.
[Publish and restart](native-operations.md#publish-and-restart) says what to use instead.

After you replace the binary, restart the unit and repeat those checks. Never delete
`/var/lib/lyracore/spacetimedb` during an upgrade: it is the node's database state. The unit binds
to loopback. Do not change its listen address to expose it.

### Protect the Realm's recovery history

The Native Host keeps the two newest valid snapshots and the commit-log segments needed to
restart from either one. Never delete files under `replicas/` by hand or run an external pruner
alongside it. A gap in the replay log can prevent recovery.

Set `LYRACORE_KEEP_FULL_HISTORY=1` before starting the Host if you need to keep all history.
This can fill the disk even with a few Characters online. It also keeps all Module logs, which the
Host otherwise deletes after 14 days. In either mode, watch the Host log for the low disk space
warning. Failed snapshot validation stops that cleanup pass.
See the [disk policy](./operations/disk-policy.md).

### Hunter pet family scale

The four scale and level endpoints appended to `game_creature_family` default to zero. Publishing
the schema disconnects clients. Reimport `dbc` to enable growth by level. Until then Hunter pets
retain their native model scale. No repair of saved pets is required.

### GameObject template flags

Publishing appends `flags` to `game_gameobject_template` and disconnects clients. Existing
templates start with zero flags. Reimport `gameobjects` before reopening the Realm so objects
marked noninteractive in the World Source reject use and doors preserve their authored flags.
