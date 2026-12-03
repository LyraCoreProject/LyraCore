# Danger zones

This page is the authority for the traps below and for schema migration rules. Each entry cost
real debugging time at least once. A change that crosses a line in §1 needs a human review before
it ships, whoever wrote it.

To deploy this revision, follow [the native operations guide](native-operations.md). It covers
backup, publication, migration calls and verification for a Realm with one Native Host and one
Shard. An existing multi-Shard Realm needs a reviewed data migration first; see
[Multi-Shard Realms](migrating-to-native-host.md#multi-shard-realms).

## 1. Do-not-touch traps

1. **`spacetime publish -c` is destructive.** It wipes the database and breaks login until
   `claim_operator` runs again. Never run it. Plain `spacetime publish` auto-migrates, or aborts
   without touching the data. `lyracore publish` refuses to forward `-c` or any other flag-shaped
   argument, so deploy through it.
2. **Migrations:**
   - A new column goes at the END of the struct with a `#[default(...)]`. That is an additive
     auto-migrate. A column anywhere else makes the publish abort.
   - SpacetimeDB SQL INSERT needs every column, and it matches values to columns by position, not by
     the names it lists. It never checks those names. No import writes SQL: every base import table
     loads through `load_rows` ([data ingestion](data-ingestion.md#full-source-import)) but the
     EventAI definitions and relay definitions, whose packed reducers stay ([ADR
     0011](adr/0011-load-world-data-through-one-row-loader.md) §3). `load_rows` names each column by
     its published snake_case name (`value_1`; it refuses `value1`) and takes an omitted column's
     published `#[default]`. The SQL writers left are the test writers.
     `Standalone::assert_sql` and the Native Host's `host.sql` pass each statement through an
     `in_table_order` (`lyracore_shared::import_sql`, or `native-host/sql_defaults.py` for the Native
     Host). That writes every published column in published order. It takes each value from the
     statement or else from the column's default, and refuses a name the table lacks or a column
     with neither, before any statement of the batch runs. These writers and
     `Standalone::insert_row` read each column's default from the published Module definition, the
     struct's `#[default]`, once per database and publish, so a new column needs nothing there.
     `spacetime describe` and `SELECT *` report the published snake_case names (`value1` as
     `value_1`), SQL accepts either name, and the `in_table_order` writers convert the statement's
     names before they compare; `insert_row` takes only the published name and names it when given
     the Rust spelling. Both `canonical` ports follow SpacetimeDB 2.14's convert_case 0.6 naming;
     recheck them when SpacetimeDB is upgraded. Any other SQL writer must name columns in table
     order. `insert_row` fills a column with neither a value nor a default with its type's zero, the
     zero Identity included. SpacetimeDB 2.14 SQL has no literal for a Timestamp, an Option, an enum
     or a Vec other than bytes, so a fixture writes a table with one of those through a reducer or
     `load_rows`.
   - Change native reducer arguments and their Host calls together. The Host and Module also share
     the BSATN layouts of `game_native_cipher` and `game_native_packet`. Update
     `native-host/src/feed.rs` with `module/src/native/mod.rs`, then run the native protocol check.
     Both sides' unit tests pin these layouts, and `game_native_motion_permit`, to the rows in
     `native-host/src/delivery_rows.rs`. Publish a Module with `game_native_motion_permit` before
     you start a Host that subscribes to it; that Host's output subscription fails without it.
   - Removing a table takes two releases: one empties it, the next deletes its declaration. See
     [Removing a table](#removing-a-table).
   - `./lyracore dev watch` permits only an unchanged Module definition. Its development Host
     compares all reducer arguments and private table layouts before it replaces the Module.
     SpacetimeDB's normal migration check does not compare reducer arguments. Use a planned
     update for schema changes; see [development reload](quickstart.md#development-reload).

   **A defaulted column's default can be a valid value, not a sentinel (#456).** `cell` was
   END-appended to the AOI-scoped tables as `#[default(0i64)]`, and 0 is the packed id of grid cell
   (0, 0). Every existing row claims that cell the moment the publish lands, and AOI looks `cell` up
   by equality. Moving entities fix themselves on their next heartbeat. Static `game_gameobject`
   rows never restamp and stay invisible until backfilled. After a publish of this shape, call
   `debug_backfill_cell_ids` as the Operator before you open the native listeners.
   When you END-append a defaulted column that something indexes or filters on, ask what the
   default means as a value. The migration will apply cleanly and still be wrong.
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
   `game_creature_spawn`, `game_gameobject`, `game_dynamic_object`). That includes the usual
   `let entities = ctx.db.game_world_entity();` handle, which is the same whole-world read one line
   later. Use `helpers::entities_near(ctx, map_id, instance_id, x, y, radius)` for a radius search
   and `helpers::in_same_partition(&e, map_id, instance_id)` for a membership test. A whole-table
   scan reads every map and every Instance, so it costs O(world) where the helpers cost
   O(neighbourhood), and it ignores the map and Instance partition that gameplay depends on.
   `partition_discipline_tripwire` in `module/src/tripwires.rs` enforces this with a per-file
   `WHITELIST` that only shrinks; a new scan fails `cargo test -p lyracore-module --lib`. Raise a
   budget only for a realm-wide or partition-managing read, with a one-line reason. A budget
   larger than the real count fails its own test.
8. **Never `.iter()` or `.count()` `game_character_quest` at runtime.** It holds every
   Character's rewarded history, so a whole-table scan costs the age of the Realm. Read one
   Character's log through `by_character_active`. `partition_discipline_tripwire` enforces this
   too; only startup, Operator and repair code may scan the table, each with its own
   `CHARACTER_QUEST_WHITELIST` budget.

### Changing the World Source

A classic-db to vmangos re-import replaces world content and changes spawn guids. Rebuild Package
Spatial Claims against the new Import Revision and recreate Instances. Classic-only quest, item
and credit ids can disappear while Character records still refer to them. Follow
[the source migration procedure](native-operations.md#move-an-existing-realm-from-classic-db-to-vmangos),
including a restored-copy rehearsal and the order of world import before Package apply.

### After every publish

Call `debug_repair_after_publish` as the Operator on the Shard. `init` does not run again on an
auto-migrating publish, so this reducer arms the interval schedules `init` arms
(`arm_interval_schedules` in `module/src/seed.rs`). It deletes and re-creates the instance reaper,
the Gateway lease reaper, the weather schedule, the Game Event pass, the Meeting Stone reminder and
the catch-all creature tick, which discards a cadence set with `debug_rearm_creature_tick`. It also
re-creates the Ground Area pass, which removes its own row while no Ground Area exists. It creates
the event reaper, melee, pet care, aura, breath, duel and honor roll schedules only when missing,
the away revocation check when a World Session is away and the check is missing, and
a Transport crossing for each Transport without one. It also sheds the Auras of each unit that
is neither a Character nor in the world, re-freezes Proc profiles, rewrites each
`E_PERSISTENT_AREA` spell effect as a [Ground Area](#ground-area-aura-migration) Aura effect, restores
missing Auction expiries, re-tags legacy auction mail as Auction Mail before the Mail Timer pass
(so a legacy "Auction won" is deleted, not returned), arms a Mail Timer for each Mail that has
none, moves each legacy Character GM level onto its Account, empties the tables nothing writes
(see [Removing a table](#removing-a-table)) and the retired motion tables (see
[Retired motion tables](schema.md#retired-motion-tables)), stamps the current time as the
respawn time of each opened or despawned world chest that has none and a template `respawn_secs`
above 0, and re-seeds the curated content and fixtures `init` seeds. That chest step reaches only a
Package or curated chest whose template already has a respawn time. An imported chest has none until
the `gameobjects` Import Family is reimported with the updated importer, which fills `respawn_secs`
from the smallest positive vmangos `spawntimesecsmin` of the entry and gives each spawn its own
range; that reimport also resets every chest to closed and clears every picked lock. `packages
apply` calls it for each Shard it publishes. A skipped call looks like a mid-session hang, not an
error.

Imported content wins over that re-seed. A seed that writes real ids skips once the importer has
stamped its family in `game_import_meta`: `spell` (Weakened Soul, Frost Armor, Chilled, Drain
Soul, Mana Burn, Stealth, Demon Skin, the stacking probe spells, the synthetic Warrior talents),
`items` (Soul Shard), `globals` (the starting spell kits, the Hunter Tame Beast kit row, the
Warrior crit rates) and `dbc` (the Boar creature family, the Riding skill line). Fixtures on
Fixture-Reserved Identifiers and the `SPELL_GROUPS` rules are written on every Shard; the
importer does not import spell groups. `seed_curated_content` in `module/src/seed.rs` holds the list.

The first run on a Shard with Mail from before the Mail Timer applies the vanilla 30-day rule
(3 days with a cash on delivery price) to that Mail. Every Mail already past its life returns to
its sender or is deleted with its copper, at 100 Mail a second. That is a maintainer decision, not
a fault.

### Removing a table

SpacetimeDB 2.14 drops a table that the new Module no longer declares only when the table is empty.
The update checks each removed table inside its transaction. If one holds a row, the publish aborts
with "Cannot remove table `…`: table contains data", and the data and the running Module stay as
they were. A scheduled table is removed the same way, with its schedule. A table that stays cannot
lose its `outbox(...)` attribute; that needs a manual migration, which SpacetimeDB does not run.

Drop an outbox table only when each of its delivery streams has every message acknowledged. The
host deletes an outbox row when its result commits, unless the Module changed the row meanwhile.
The drop keeps the table's `st_outbound_stream` rows. When the host starts, it resumes each stream
with an unacknowledged message, fails to read the dropped table, and stops delivery for every outbox
of the Shard. To check, read the table's `table_id` from `st_table`, then each `st_outbound_stream`
row with that `outbox_table_id`: `ack_prefix` must equal `next_seq` minus 1. A table with no stream
row never sent a message.

Dropping a table puts a disconnect of every client in the plan, so the plan is client-breaking.
`policy=Compatible` refuses it; `./lyracore dev watch` sends that policy, and the Native Host's
development reload refuses any definition change. `./lyracore publish` runs `spacetime publish
--yes`, which acknowledges the plan with its token and `policy=BreakClients`, so it accepts the
drop. `module/tests/table_removal.rs` publishes each case.

Each World Session holds its own client connection to the Module (`native-host/src/mod.rs`), so the
disconnect ends every World Session on the Shard: the Module's `client_disconnected` reducer closes
it. A manual run on the pinned Native Host showed it: the World Session closed, and a new one
connected after the publish.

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

Remove a table in two releases. One release is enough only when no Module that a Shard may still
run writes the table, so that it is already empty on every Shard. [Dead peer outbox
removal](#dead-peer-outbox-removal) is such a case. Count the table's rows on every Shard before
that publish.

1. Release N stops every write to the table and adds it to `empty_retired_tables` in
   `module/src/operations.rs`. If the table has a `character_owned!(delete, …)` sweep, release N
   also adds it to `TRANSFER_TABLES_OLD_BLOBS_MAY_LACK` in `module/src/transfer/transport.rs`; see
   Character Transfer below. Publish release N to every Shard and call `debug_repair_after_publish`
   on each. The repair deletes any rows the table still holds. `./lyracore publish` does not call
   it; `lyracore packages apply`, `lyracore import` and `lyracore dev up` do.
2. Release N+1 deletes the declaration. Publish it as a planned update with gameplay closed.

A Shard that skipped release N, or that gained a row after its repair, makes release N+1 abort
without touching data. Publish release N there or call the repair again, then retry.

Also check these before release N+1:

- **Character Transfer.** `module/build.rs` builds the Transfer manifest from the
  `character_owned!(delete, …)` sweeps, and each blob carries an entry for every manifest table even
  when it has no rows. Release N accepts a blob from release N+1 that lacks the table, because the
  table is in `TRANSFER_TABLES_OLD_BLOBS_MAY_LACK`. Release N+1 must accept a blob from release N
  that still names the table, and refuse one that carries rows for it: it lists the table in
  `TRANSFER_TABLES_DROPPED`, which the first such release adds. A Shard still on the release before
  N refuses a blob from release N+1, which is one more reason release N must reach every Shard
  before release N+1 reaches any. Delete a `TRANSFER_TABLES_DROPPED` entry once every Shard runs
  release N+1 and no Escrow from release N remains.
- **A split Realm.** Shards are published one by one, so Shards on N and N+1 exchange Transfers and
  IDC calls for a while. Both rules above must hold in both directions.
- **A Transfer in flight.** `begin_transfer` stores the blob before the publish and the import can
  run after it, on either release.
- **Upgrade tests.** A test that publishes an old Wasm, writes rows, and then publishes the current
  Module skips release N. It must empty the dropped tables first, as the repair would.

### Legacy terrain

Terrain moved into Geometry Generations ([data ingestion](data-ingestion.md#geometry-generations)).
`game_terrain_chunk` and `game_terrain_deep_water` keep their declarations, and nothing writes them
outside the `debug_put_legacy_terrain` test fixture (`package_test_fixture` only). They differ from
[Removing a table](#removing-a-table)
in one way: a map without an active terrain generation still reads them, so a Shard published with
this change keeps its terrain until the Operator reimports it, and `debug_repair_after_publish`
does not empty them. The terrain import deletes a map's legacy rows once that map's generation is
active, through `remove_legacy_terrain`, which refuses a map that has none. A Shard whose legacy
tables still hold rows for a map nobody reimports keeps reading them.

The release that deletes their declarations, and with them the legacy read in `terrain.rs` and
`debug_put_legacy_terrain`, waits for:

- every Shard to hold no row in either table ([the rollout](operations/terrain-rollout.md#upgrade)
  lists the maps left and what to do for one the profile no longer names). A Shard that still
  holds rows makes that publish abort without touching data;
- the Package API to drop its `TerrainChunk` and `game_terrain_chunk` exports
  (`module/tests/package_api/contract.rs`), a contract change for Packages;
- no Package to name the table. The playerbots load fixture writes `package::fixture::put_terrain_cells`
  since this release.

The release before it is this one.

A fixture never writes terrain or navigation on a Shard that imported it. The fixtures write only
into a map's fixture generation, and refuse while the Shard holds any imported generation of their
kind, on any map, or any legacy row of their kind. The check is per Shard: an Instance Shard of a
split Realm imports neither terrain nor navigation, so an Operator-only Package fixture can still
write there. The reducers (`debug_put_terrain_cells`,
`debug_put_navigation_cells`, `debug_clear_navigation_cells`, `debug_raise_wall`,
`debug_assert_unreachable_goal_stops_at_wall` and the legacy writers) exist only in a Module built
with `package_test_fixture`, which no Realm publish enables. The `package::fixture` terrain and
navigation operations exist in every `debug_reducers` build, which a Realm publish uses, because
the playerbots debug fixtures that call them compile there: they refuse by the same rule, so they
write only on a Shard that never imported terrain or navigation.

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
`package::fixture::put_navigation_cells` and `remove_navigation_cells` since this release; its
transfer upgrade test still imports through the pinned predecessor Module's `import_nav_chunks`,
which writes the legacy table before the upgrade it tests.

The navigation fixtures follow the rules [legacy terrain](#legacy-terrain) states for fixtures.

### Vendor stock migration

`game_npc_vendor` end-appends `restock_seconds` and `stock_flags` with typed zero defaults.
The private `game_vendor_stock` and `game_vendor_stock_runtime` tables start empty. Publish the
Module before starting the updated Native Host: its first connection announces a process identity
through `native_vendor_stock_runtime`. A new process identity clears stock; reconnects and Module
publication within one Host process retain it. An older Module lacks that reducer and the updated
Host refuses the connection. No native delivery row or existing reducer argument changes. Upgrade both Module and Host for
restart resets; an older Host does not announce a new process.

Reimport the `items` Import Family once, with the updated importer, to gain stock and restock on
an existing Realm. This is one cold import of the source item catalogue, creature loot and vendor
offers; it clears current stock counters. Item templates at or above the Operator Template Range
floor survive, including Operator-created items. Loot and offers that refer to those item entries
or creature entries survive too. Imported rows must not collide with their retained row IDs.
Before its first write, the importer refuses a plan that would leave any owned Item or retained
loot/offer without an item template. A source entry removed from the new catalogue can therefore
block the import; resolve it through a reviewed content migration before retrying. These checks
assume a cold import with no concurrent content edits or Item grants.
Package claims replay only when `--packages` is supplied; replay does not restore Operator edits.
With that flag, the same preflight also refuses removal of an owned or referenced Package Item
template that the enabled Package claims would not restore.
The import does not replace Characters or their owned Items. Supply the same client Data directory
(`--dbc`) required by the items import's Random Property validation; no separate DBC catalogue
reimport is needed for vendor stock.
Without that reimport, the zero restock interval preserves today's purchases: the list shows the
configured maximum and purchases do not consume stock. Seeded and authored offers with a zero
interval keep that behavior. Direct SQL INSERTs must supply both appended columns; shared import
SQL defaults fill older inserts. Rust Packages that construct `NpcVendor` must supply both fields.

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

### Absorb school migration

No schema changes. A school absorb Aura (aura 69) now takes damage only when its `eff_p0` school
mask covers the damage's school, and a Mana Shield (aura 97) is an `A_ABSORB` row marked by
`p0_kind` `P_MANA_SHIELD_MASK`, with its school mask in `p0` and its mana cost per absorbed point
in `p1`; see [Absorb auras](schema.md#absorb-auras). School absorbs run first, then Mana Shields,
which spend that mana and absorb no more than the unit's mana pays. Reimport the `spell` family
straight after the publish, then call `debug_repair_after_publish`. Until the reimport a Mana
Shield row has mask 0 and no marker, so it absorbs nothing, and a live Mana Shield Aura keeps that
until the repair copies the new row onto it. Every other absorb row already carries its mask.

### Attack time migration

`game_world_entity` gains `swing_time_ms` and `off_hand_swing_time_ms`, END-appended with default 0.
They cache UNIT_FIELD_BASEATTACKTIME and its off-hand twin as viewers read them, haste applied, so
one diff in `native/visibility.rs` sends a VALUES update when either changes. `recompute_sheet`
writes them for Characters and creatures; the spawn builders and `take_template` set a creature's
at birth. Publish repair and world entry recompute them for connected Characters; a unit left at 0
sends one redundant VALUES at its next recompute. They are derived and do not cross Character
Transfer. No reimport is owed.

### Base reputation migration

`game_faction` gains `base_standing_2` to `base_standing_4`, `base_race_mask_1` to
`base_race_mask_4` and `base_class_mask_1` to `base_class_mask_4`, end-appended with default 0.
`base_standing` keeps slot 1. A Character starts each faction at the first slot whose race and
class masks admit it, a zero mask admitting all, and at 0 when none does. Until a reimport every
mask is 0, so slot 1 admits every Character. Interaction refusal now reads that base for a faction
with no stored row instead of the faction templates, so until the reimport a Character counts as
Friendly to the other team's capital cities (their slot 1 holds 3100) and their vendors, taxis and
quest givers serve it. Reimport the `dbc` family straight after the publish. Shared import SQL
defaults fill older inserts.

`SMSG_INITIALIZE_FACTIONS` and `SMSG_SET_FACTION_STANDING` now send a stored standing less the
Character's base (trap 4). A reputation pane for a faction with a non-zero base drops to the correct
value: the client used to add its base to the full standing.

Every `game_player_reputation` row written before the reimport holds slot 1's base. Order: publish,
reimport the `dbc` family straight away, and the `dbc` stamp from `stamp_import_meta` runs a
one-shot repair. It sets each row to `standing - base_standing + the Character's base`, clamped,
and records the `repair_base_standing` family in `game_import_meta` so it never runs again. It
skips, and records nothing, until some reputation faction has a non-zero mask, and while any
Character with a reputation row is in Transfer; a later `dbc` stamp then runs it. Do not write rows
on new masks before the stamp: the repair would shift them too. Move no Character between Shards
until both Shards have run the repair, because a Transfer carries its rows unchanged.

### Battleground migration

The private tables in `module/src/battleground/tables.rs` and the scheduled
`game_battleground_tick` are new and start empty. No existing column, reducer argument or Native
Host delivery layout changes, so no Package builds a changed row and connected World Sessions stay
connected through the publish. `debug_repair_after_publish` has nothing to arm: the tick arms
itself when a Character queues.

**A publish alone changes this for players**, on a Realm of one Shard:

- A battlemaster, `CMSG_BATTLEFIELD_LIST`, `CMSG_BATTLEMASTER_JOIN` and `CMSG_BATTLEFIELD_PORT`
  answer as before, with the empty list or "Battlegrounds are not available on this realm.",
  because `game_battleground_template` is empty.
- `CMSG_BATTLEFIELD_STATUS`, `CMSG_LEAVE_BATTLEFIELD`, `MSG_PVP_LOG_DATA`,
  `MSG_BATTLEGROUND_PLAYER_POSITIONS`, the two spirit guide requests and `CMSG_BATTLEFIELD_JOIN`
  now send nothing to a Character that is in no queue and no battleground. They sent empty answers
  before. vmangos is silent there too.
- A Character stored on map 30, 489 or 529 that no battleground admits enters the world at its
  home when it logs in, as vmangos sends it to its homebind. A teleport to those maps is refused
  to a Character with no place in a battleground there; the Operator's `debug_teleport` still
  reaches them.
- A pet follows its owner through every teleport to another map or Instance, not only out of a
  battleground. It was dismissed when the client took longer to load than the wait for the next
  pet pass, at most four seconds. A pet told to stay now crosses with its owner too. See
  [Battlegrounds](instance-lifecycle.md#battlegrounds).

A Realm with a Realm Shard keeps every old answer on every Shard, after the import too; see
[Battlegrounds](instance-lifecycle.md#battlegrounds).

Then, with play stopped as for any base import (its first batches hold the Shard for seconds, see
[data ingestion](data-ingestion.md#full-source-import)) and with the updated importer:

1. Publish the Module first: the `battlegrounds` Import Family loads through the Row Loader, which
   refuses a Module without its tables.
2. Reimport `spell` with `--dbc`. `game_spell.aura_interrupt` gains four bits, see
   [Aura interrupt bits](schema.md#aura-interrupt-bits). Until then no spell carries them: a flag
   carrier keeps its flag when it mounts, stealths or gains a school immunity, and the 51 other
   spells that carry one of the bits keep their Auras through those events, as before this
   change.
3. Import `--family battlegrounds`, or run the full `import-world.sh`, which does both. No other
   reimport is owed on a Realm whose `creatures`, `gameobjects` and `dbc` families came from the
   same World Source and a World Import Scope that holds map 489: the family names the flags,
   gates, buffs and spirit guides by the guids those families already wrote, and the start
   positions and graveyards by their `game_graveyard` ids. On a narrower scope the family imports
   the template without its spawns and reports each as `battleground_event_spawn_absent`; a
   battleground there has no flags, so widen the scope and reimport `creatures` and `gameobjects`
   first.

The imports need no Shard clear and no repair, and Warsong Gulch is playable from the next queue
join.

### Buyback migration

`game_buyback_item` and `game_buyback_state` are new private tables. Existing table layouts and the
Native Host delivery layouts do not change. Use the normal planned publish and
`debug_repair_after_publish`; no Shard clear or content reimport is needed for buyback.

The legacy `game_character_buyback` table keeps its schema for additive migration. Its snapshots
cannot restore Item identity and are discarded by the repair reducer or the Character's next login.
The repair reducer ends connected World Sessions that have no `game_buyback_state` row. Their
clients discard legacy buyback links, prices and synthetic objects; the next login starts a fresh
ring and timestamp origin. World Sessions that already have buyback state stay connected. Run the
repair reducer before play resumes after the upgrade, even when the legacy table is empty.
A Handoff or World Port within one World Session preserves buyback, including its login origin
and paused Temporary Enchantments. Logout and fresh login discard it, including login after a
crash or a sessionless Transfer. Carried and banked Items retain their existing rows and GUIDs.

The Character Transfer table list now carries buyback without changing table layouts or the blob
format. The existing compatibility path fills both tables empty for older manifests that omit
them, so sessionless import and fresh login still work. A native World Port requires the original
buyback session row and refuses import atomically if it is absent; an older destination refuses
the new manifest tables. Update both Shards before moving active World Sessions. Retain the source
copy after a refusal and do not attest an import that failed. The older Item row codecs remain
explicit in `module/src/transfer/legacy_item_rows.rs`.

### Call for assistance migration

`game_faction_template` gains `flags`, end-appended with default 0. The private one-shot
`game_creature_assistance_call` schedule is new and starts empty. Reimport the `dbc` family
straight after the publish. Until then no faction template carries the respond-to-call-for-help
flag, so no creature answers a Call for Assistance, including the pack mates that joined a
proximity pull before this revision. Direct SQL INSERTs must supply `flags`; shared import SQL defaults fill
older inserts. No repair is needed.

### Channel per-second cost migration

`game_spell.cost_per_second` holds the Spell.dbc manaPerSecond ([channel per-second
cost](schema.md#channel-per-second-cost)). It is END-appended with default 0, so no repair is
needed. Publish through a planned update; development reload requires an unchanged schema.

Until you reimport `spell`, every row has 0 and Health Funnel and Reconstruct cost nothing per
second. Reimport `spell` from this revision before play resumes. A Package Delta written before this
revision has no `cost_per_second`, so its new spells cost nothing per second. Emit the Package again
from a Base Snapshot of this revision, or set the field, before you apply it. `CastRefusalReason`
gains `Fizzle` (code 37), which the cast result reports as `SPELL_FAILED_FIZZLE`.

### Chest despawn and spawn respawn range migration

`game_gameobject` gains `respawn_min_secs` and `respawn_max_secs`, end-appended with default 0, and
`despawned`, end-appended with default false. Both defaults keep a row written before the publish
working as before: 0 and 0 mean the spawn has no range of its own and takes its template's
`respawn_secs`, and false keeps the object shown. No backfill is needed. Reimport the `gameobjects`
Import Family so each source spawn carries its vmangos `spawntimesecsmin` to `spawntimesecsmax`
range; until then every spawn of a chest entry keeps the entry's smallest positive time.

A chest opened before the publish keeps its respawn time. When that time comes the chest despawns,
and it respawns one respawn delay later. A Package that builds a `GameObject` row must set the three
new fields, so its branch pins a Core revision with them.

### GameObject pool migration

`game_gameobject_pool_member` gains `rotation_0` to `rotation_3`, `respawn_min_secs` and
`respawn_max_secs`, end-appended with default 0. The private `game_gameobject_pool_link` and
`game_gameobject_pool_copy` tables are new and start empty. `game_gameobject_pool.in_place` keeps its
column but nothing reads it. No other layout changes, and no Package builds a pool row.

A Realm published without a reimport behaves as before: every imported chest, herb and ore
placement is a static spawn, and the pool seeded at `init` (map 0's copper and tin vein) keeps
rolling. One thing changes for that pool and for any pool written by hand: a used member's
replacement now waits hidden for its respawn delay. A pool member's respawn no longer rolls the
pool again.

Publish the Module before you reimport: the importer calls the new `arm_pools` reducer. Reimport
the `gameobjects` Import Family to import the pools. The reimport replaces every pool row,
including the seeded pool, and writes no static spawn for a pooled placement. Its first
`game_gameobject` batch removes every old object, also when a slice holds only pooled placements.
The importer then rolls the open-world pools through `arm_pools`, in batches that bring up at most
250 objects each. Only the rolled members are up
afterwards: about 6,700 of the 32,550 pooled placements in the full world. A rerun writes the same
rows and rolls each pool once again, never twice over. `arm_all_pools` refuses a Realm with more
than 250 top-level pools, so `import-world.sh` no longer calls it. An Instance created after the
reimport rolls the pools of its map; a running Instance has lost its objects to the reimport, as
before, and gets them back when it is created again. Shared import SQL defaults are not needed: the
importer writes every member column.

The import floors in `importer/scripts/import-world.sh` count the GameObjects the import wrote,
static objects plus pool members, so a roll that shows only some members does not fail them.

### Game event migration

The private `game_event`, `game_event_link`, `game_event_pool`, `game_event_status` and
`game_event_override` tables and the `game_event_schedule` scheduled table are new and start empty.
No existing column or reducer argument changes, so no Package builds a changed row.

**A publish alone changes nothing a player sees.** With no link, every spawn shows as before, and a
creature population member's `event_ids` keep its positive-event members out of selections as
before: creatures tied to an event stay parked, creatures tied to its absence stay up, and event
GameObjects stay up. Call `debug_repair_after_publish`, which arms the Game Event pass; it has no
work until links exist.

Then import in one of these orders, with the updated importer:

1. The full `import-world.sh` run. Its links are written before the spawn batches, so every spawn
   and pool comes up in its event's state.
2. `--family creatures` or `--family gameobjects`. Each also writes the `events` family before its
   spawn batches, so links always name the spawns the import writes.
3. `--family events` alone. It clears `game_event_status`, and the minute pass then brings the
   existing world to each event's state, at most 500 changes a minute: the full world links about
   12,000 GameObjects and 3,000 creatures, so a Realm imported before this change settles within
   about half an hour. A population whose selection was made while `event_ids` kept its members out
   rolls again the first time its event shows it.

A rerun writes the same rows. Operator holds survive an import; `debug_event_clear` releases a hold
whose event an import removed. An importer from before this change re-importing `creatures` writes
`event_ids` but no links; if no `events` import ever ran, the Realm keeps the behavior before Game
Events, otherwise the existing links still name the same spawns.

### Game event condition migration

`game_creature_loot` and `game_fishing_loot` gain `event_entry`, `event_reversed` and
`equal_chance`, end-appended with defaults 0, false and false; shared import SQL defaults fill older
inserts. Rust Packages that construct `CreatureLoot` must supply all three fields. A Package Delta
fishing loot claim cannot name them, so a Package fishing row has no event and no equal chance. The
stored EventAI `EventPredicate` gains `GameEventRunning` and `GameEventNotRunning` after its
existing variants, so stored rules keep their discriminants; SpacetimeDB classifies the appended
variants as a client-breaking change, which a normal publish acknowledges without deleting data (see
[command lists in EventAI](data-ingestion.md#command-lists-in-eventai)). `game_gossip_condition`
keeps its columns and gains kind 12 as data. No reducer argument changes.

**A publish alone changes nothing a player sees.** Every loot row still has no event, so event
loot such as the Hallow's End Pumpkin Bag and the winter fish keeps dropping all year; every
imported type-12 gossip condition is still stored as the unavailable sentinel, so its options stay
hidden; and the EventAI import left the rules on an event out.

With the updated importer, reimport `items` for creature loot (a cold import of the item catalogue,
creature loot and vendor offers; see [vendor stock migration](#vendor-stock-migration)), `loot`
for fishing loot, `gossip` for gossip conditions and `creature-ai` for EventAI rules. Each family
takes effect alone. A rerun writes the same rows. A corpse rolled before the `items` reimport keeps
the loot it rolled.

### Game event creature data migration

The private `game_event_creature_data` table is new and starts empty. The private
`game_event_status` gains `next_creature_data_id`, end-appended with default `u64::MAX`, so a status
written before the publish has no creature data work left. No reducer argument changes and no
Package builds or reads either table. A publish alone changes nothing a player sees: with no rows
every creature keeps its own template and equipment.

With the updated importer, run `--family events` again; a `creatures` or `gameobjects` import also
writes it. The import writes the table and clears `game_event_status`, so the next minute pass
brings each living creature with a row to its running events' data: about 570 rows in the full
world, within two passes. A rerun writes the same rows and walks the running events' creatures
again, so it casts each start spell again whose aura the creature no longer has. A corpse takes the
data when it respawns.

### Game event mail migration

The private `game_event_mail` and `game_event_started` tables are new and start empty. No existing
column or reducer argument changes, so no Package builds a changed row. The first Game Event pass
after the publish records each running event in `game_event_started` without mail, because
`game_event_mail` is still empty.

With the updated importer, run `--family events` again. A `creatures` or `gameobjects` import also
writes the `events` family. The pinned World Source has no `game_event_mail` rows, so the import
writes none. An imported row for an event that is already running sends nothing until the event's
next start, as vmangos sends nothing for an event that resumes. A rerun writes the same rows and
sends nothing.

### Game event mailing migration

The private `game_event_mailing` table is new and starts empty. No existing column or reducer
argument changes, so no Package builds a changed row. An event already running at the publish has
no mailing, and one that starts afterwards queues its mail. A publish or restart keeps a queued
mailing, which carries on at its cursor on the next minute pass. A mailing copies the values of its
`game_event_mail` row, so an import that replaces the mail rows leaves a queued mailing as it was,
and the next start queues the new rows.

### Game event quest and vendor migration

The private `game_event_quest` and `game_event_vendor_item` tables are new and start empty. No
existing column or reducer argument changes, so no Package builds a changed row. A publish alone
changes nothing a player sees: with no rows every quest is offered and every vendor item sold, as
before.

With the updated importer, run `--family events` again. A `creatures` or `gameobjects` import also
writes the `events` family. The import writes both tables, so event quests and event vendor items
follow their event at once. A rerun writes the same rows.

### Chest money and item loot migration

`game_item_template` gains `lock_id`, `money_min` and `money_max`, and `game_gameobject_template`
gains `money_min` and `money_max`, all end-appended with default 0. The public `game_item_loot`
table and the private `game_loot_money` table are new and start empty. Shared import SQL defaults
fill older inserts.

Between the publish and the reimport, `item_flags` already carries `ITEM_FLAG_LOOTABLE`, but
`game_item_loot` is empty and every `lock_id` is 0. Every clam, lockbox and coin pouch then opens to
an empty Loot Window, with no Lockpicking check, and release destroys it. Reimport the `items` and
`loot` families before players can reach the Realm. Reimport `gameobjects` for chest money; until
then chests give no money.

`game_loot_money` is a Character-owned Transfer table. A blob from an older source lacks it and
imports with no purse rows; an older Shard has opened no item. An older destination refuses the new
manifest, so update both Shards before moving active World Sessions.

### Control aura source migration

An `A_CONTROL` effect's `p1` now keeps its source aura id, and the Module reads it to release a
Character's Loot Window on a Polymorph, Gouge, charm or possess. No schema changes. Reimport
`spell`, then call `debug_repair_after_publish` to copy the new `p1` to live control Auras. Until
the reimport, every control effect keeps `p1` 0: a stun or fear still releases the window, and a
confuse, charm, possess or Gouge leaves it open, as before.

### Corpse AOI migration

The native runtime indexes `game_corpse` by map, Instance and `cell`. The end-appended `cell`
column defaults to zero, which is also a valid cell. After you publish this schema to an existing
Shard, call `debug_backfill_cell_ids` as the Operator before you open the native listeners. It
restamps corpse positions as well as the other spatial tables. New corpses stamp their cell on
insertion; corpse decay and Instance teardown use their time and Instance indexes.

### Creature call for help migration

`game_creature_template` gains the END-appended column `call_for_help_range` with default 5.0,
vmangos's in-code default, so every existing template keeps its Call for Assistance. A range of 0
turns the Call for Assistance and the Call for Help off for that template. From the publish on, a
creature that fights more than 10 yards from its respawn point calls friendly creatures within 5
yards for help, until a reimport of the `creatures` family fills each template's own range from the
World Source. A live creature reads its template's range on each call and keeps no copy, so it
needs no repair, respawn or `debug_repair_after_publish` step. Package Deltas may claim the column;
one that omits it keeps the default. The Operator Content API does not carry it, so a created
template has range 5.0 and an update keeps the template's range. Direct SQL INSERTs may omit it;
shared import SQL defaults fill older inserts.

### Creature mana migration

`game_creature_template` gains the END-appended columns `mana`, `max_level_mana` and `unit_class`,
and `game_creature_level_stats` gains `mana`, `intellect` and `spirit`, all with default 0. Until a
reimport of the `creatures` family every creature keeps zero mana, as before. After it, a creature
spawns or respawns with its level's mana; a creature already in the world keeps zero mana until it
respawns or takes another template, and the reimport respawns every creature. A pet holds no mana
whatever its template's. A creature's CREATE now carries its non-zero `UNIT_FIELD_POWERn` and
`MAXPOWERn` words, and a change to its current power reaches viewers in a values update. A live
creature reads its template and level row on each regeneration in combat and keeps no copy, so it
needs no repair or `debug_repair_after_publish` step. Package Deltas may claim the template columns;
one that omits them keeps the defaults. The Operator Content API does not carry them, so a created
template has no mana and an update keeps the template's own. Direct SQL INSERTs may omit them;
shared import SQL defaults fill older inserts. The Source Profile now approves
`creature_template.mana_multiplier` and the `creature_classlevelstats` columns `mana`, `intellect`
and `spirit`.

### Creature school immunity migration

`game_creature_template` gains the END-appended column `school_immune_mask` with default 0, which
means no template immunity, so every existing template is unchanged until a reimport. Reimport the
`creatures` family to fill it from the World Source; then a creature whose vmangos template names a
school takes no white swing or damage shield damage of that school, and a creature immune to
physical damage is a low-priority victim. A live creature reads its template's mask on each check
and keeps no copy, so it needs no repair, respawn or `debug_repair_after_publish` step. Package
Deltas may claim the column; one that omits it keeps the default. The Operator Content API does not
carry it, so a created template has no school immunity and an update keeps the template's mask.
Direct SQL INSERTs may omit it; shared import SQL defaults fill older inserts.

### Creature spell list migration

The public `game_creature_spell_list` and `game_creature_spell_list_slot` and the private
`game_creature_spell_list_state` are new and start empty. No stored column and no reducer argument
changes, and the Native Host decodes none of the three. Adding a table disconnects no client. A
publish alone changes nothing a player sees: with no list rows every creature keeps its Flat Cast
from `game_creature_cast` and `game_creature_spell`.

Reimport the `casts` family with the importer of the same checkout to fill the two public tables:
at the pinned World Source the full world holds 2,634 templates with a list. The reimport clears
`game_creature_cast` and `game_creature_spell`, as it did before, and now writes no row to
either; Package replay restores Package rows. From then on a creature whose entry has no row in
either table casts from its list and stands at range only while a slot with the main ranged spell
flag casts ([schema](schema.md#creature-spell-lists)). A creature whose entry has a row in either
table keeps its Flat Cast and runs no list, so an authored cast outranks the imported list. A
fighting creature picks its list up at its next cycle firing, so no respawn or
`debug_repair_after_publish` step is needed. A Realm that publishes without reimporting keeps the
old rows and their behaviour.

Two things read the first-spell rows the reimport no longer writes. A Character's pet takes its
action bar spell and its cast from its template's `game_creature_cast` row, so after the reimport
a pet whose template had a list shows and casts no template spell. Merge the pet spell casting
change before a `casts` reimport: it gives a pet its own tables. A Package `update` of a
`game_creature_cast` row needs the base row, and no list template keeps one; a Package gives such
a creature a Flat Cast with `game_creature_spell` rows. `import-world.sh` checks
`FLOOR_SPELL_LIST_TEMPLATES`, `FLOOR_SPELL_LIST_SLOTS` and the Imp, Defias Pillager, Kobold
Geomancer and Defias Knuckleduster slots in place of the cast-row and rotation floors.

### Creature template equipment migration

The public `game_creature_equipment` table is new and starts empty. The public
`game_encounter_equip` gains the END-appended columns `main_hand_item`, `off_hand_item` and
`ranged_item` with default 0; a row written before the publish keeps its displays and sends no
item class, subclass, inventory type or sheath. No reducer argument changes. Packages read
`game_encounter_equip` displays, which keep their meaning, and neither build nor claim the new
table. A publish alone changes nothing a player sees: with no equipment rows every creature shows
what it showed before.

Reimport the `creatures` family to fill the table: 5,182 choices for 5,140 templates in the full
world of the pinned World Source. The Source Profile now also approves `creature_equip_template` and
`game_event_creature_data`, which the `events` family already read. A creature takes its template
equipment as it enters the world; the reimport despawns every creature and the respawn pass brings
each back armed. Nothing arms a living creature in place. A creature's CREATE now carries its
virtual items, so a viewer no longer receives them as a separate values update after the CREATE.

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
Calls](architecture.md#peer-calls). This release is publish A of [ADR 0010 decision
6](adr/0010-peer-call-channel.md#6-upgrade-keep-drain-drop). It writes nothing new to the six tables
below, and it keeps their `idc_` receivers, result reducers and retry reducers. Rows queued before
the publish therefore still deliver; their results settle by the Peer Call rules, and a resend goes
through `game_peer_call`.

On a split Realm, Shards on the two releases call each other until every Shard runs publish A. A
Shard on the older Module has no `idc_peer_call`, so calls to it are Undelivered and resend every 30
seconds at most until it is published. A Package creation Request or Grant, or a relocation Import,
stays Pending meanwhile instead of settling `Refused`. A Package guild request to it is dropped, as a
refused one was before. Calls from the older Shard reach the kept receivers. A reply leg waits too:
a Grant from a Realm Shard on publish A to a World Shard on the older Module stays Undelivered until
that World Shard is published, and its request stays Pending.

Do not delete a Shard's database while another Shard holds Peer Calls toward it. The host then
fails each delivery before any reducer runs and resends it forever at its own level; the Module
never sees a result, so no rule settles the call and the outbox stream stays blocked. Remove the
Shard from every Peer Shard listing first and let its calls drain or [abandon
them](character-transfer.md#abandoning-a-peer-call).

Publish B deletes the six tables and their reducers. Before it, run on every Shard:

```sql
SELECT COUNT(*) AS n FROM game_package_creation_delivery;
SELECT COUNT(*) AS n FROM game_package_creation_retry;
SELECT COUNT(*) AS n FROM game_package_guild_delivery;
SELECT COUNT(*) AS n FROM game_package_guild_retry;
SELECT COUNT(*) AS n FROM game_package_relocation_delivery;
SELECT COUNT(*) AS n FROM game_package_relocation_retry;
```

Each must return 0, and every Shard must already run publish A, because an older Module still writes
these tables. On a Shard that ever held a Shard role, also check the delivery streams of the three
`_delivery` outboxes as [Removing a table](#removing-a-table) says. Publish B is client-breaking:
publish it as a planned update with gameplay closed. A Shard that never held a Shard role never wrote
these tables, so there publish A and publish B may be one publish.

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
`MESSAGE_CEILING_BYTES` in `module/src/peer.rs`: 1 MiB. The body is never larger than the row,
because it leaves out the id and target columns, and HTTP headers do not count toward the limit. The
other half keeps the receiving reducer's copies of its arguments small and leaves room for a layout
change. `outbox_ceiling_architecture_test` in `module/src/tripwires.rs` fails when code inserts
into an outbox table any other way; its `RAW_OUTBOX_INSERTS` budget names each file still exempt and
the bound that keeps its rows small. Raise the ceiling only together with the Host limit.

A refused message commits nothing on its lane. What else happens depends on the lane:

| Lane | A message over the ceiling |
| --- | --- |
| Character Transfer (`game_native_transfer`) | Measured with a 64 KiB margin when the teleport is asked for, and checked again at departure; refused, or the Escrow aborted and the Character turned back, see [a Character too large to Transfer](character-transfer.md#a-character-too-large-to-transfer) |
| Peer Calls (`game_peer_call`) | Settled at once as Abandoned by its kind's rule, with the size as the reason ([Peer Calls](architecture.md#peer-calls)) |
| Mail Parcels (Peer Call kind 12) | Sent with `peer_call::try_send`, which returns the size instead of settling the call. A new letter stays on the sending Shard until its Mail Expiry; a parcel waiting to route stays in `game_mail_forward_retry`. An error names it |
| Account updates, Realm deliveries, Package party commands | Dropped with an error in the log |
| Instance admissions (Peer Call kind 11) | Sent with `peer_call::try_send`; one over the ceiling refuses the entry, so the player sees "Unable to enter that dungeon" at once. An entry refusal over the ceiling is logged, and the entry's 60 s deadline settles it |
| Peer Reports (`game_peer_report`) | Never reached: a report is built under the ceiling less its row's other columns, and a single key or Group event too large alone is held or dropped; a refusal at the queue would reschedule the report |
| Old Group and guild snapshots (`game_world_party_update`, `game_world_guild_update`) | Only their kept retry reducers still write them, resending a snapshot queued before Peer Reports that already reached its target once, so under the host's 2 MiB; one over the ceiling is dropped with an error, since a Peer Report carries the current state |
| Profile changes and reports, presence, commands | Each carries one Character's facts, one client request, or at most 128 profiles; a refusal is logged, or fails the request that sent it |
| Every other lane | The reducer that queued it fails and commits nothing |

Mail is the one store a player can grow without bound: a send is refused at the Mail Limit, but a
returned letter reaches its sender however full the mailbox is. A letter holds at most 64 bytes of
subject and 500 of body: 659 bytes as a Mail row (95 bytes and its two strings), 663 in a Transfer
blob. The rest of a full Character is about 150 to 400 KB, so about 980 to 1,350 letters carry it
past the ceiling.

#### A Character too large to move

Its log line reads "Character N stays on this Shard, its Transfer refused: ...". Count what it holds
and remove its oldest letters until it fits; each letter carries at most about 663 bytes:

```sql
SELECT COUNT(*) AS n FROM game_mail WHERE recipient_guid = N;
SELECT id, money, cod, item_entry FROM game_mail WHERE recipient_guid = N;
```

```
spacetime call <shard> operator_delete_oldest_mail 'N' <count> false
```

With `false` it deletes only plain letters, oldest first, each with its Mail Timer and Item Text,
and skips any letter with an item, copper or cash on delivery. With `true` it also returns those
letters to their senders through the normal return path; one nobody can take back is skipped, never
destroyed. Quote the guid, as [the u64 rule](#2-tooling-gotchas) asks. Mail is the one store a
player grows without bound, so a structural fix, sending a Character's letters on the mail
forwarding lane after its Transfer instead of in it, is left for a later change.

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
This recovery is not tested. A Transfer so delivered imports on the target like any other.

### Transport boarding migration

This release adds the private table `game_transport_boarding`. An added table disconnects no client,
and nothing runs after the publish. It starts empty, so a Passenger aboard at the publish has no
boarding point: if a crossing to another Shard refuses it for its size, it goes to a graveyard of its
team. The table is in `MANIFEST_EXCLUDE`, so Transfer blobs do not change and Shards on either release
exchange Transfers as before.

### Publishing this release

This release carries ADR 0010 steps 2, 3 and 4.1, Realm Fan-outs with Parked Lines, and the terrain and navigation
Geometry Generations. Publish it once, in this order:

1. Close gameplay. The Party, Guild and Auction notes need it: a command still queued in an old
   outbox could land after a newer one sent as a Peer Call.
2. Publish every World Shard, then the Realm Shard, in one window; publish A of every step is in
   this one Module. World Shards go first so that no Realm Fan-out reaches a World Shard that cannot
   run it ([Realm Fan-outs](#realm-fan-outs)).
3. Run [After every publish](#after-every-publish). Reimport terrain and navigation when you choose;
   until then each map keeps its legacy rows ([Legacy terrain](#legacy-terrain), [Legacy
   navigation](#legacy-navigation)).
4. Open gameplay.
5. Later, publish B of steps 2 and 3, in one client-breaking publish with gameplay closed, after
   the queries in [Party outbox removal](#party-outbox-removal) return 0 on every Shard.

The notes for this release, each of which this order satisfies: [Realm projection outbox
removal](#realm-projection-outbox-removal), [Presence outbox removal](#presence-outbox-removal) and
[Profile outbox removal](#profile-outbox-removal) (step 3); [Mail](#mail-outbox-removal), [Realm
communication](#realm-communication-outbox-removal), [Instance](#instance-outbox-removal),
[Auction](#auction-outbox-removal), [Guild](#guild-outbox-removal) and [Party](#party-outbox-removal)
outbox removal (step 2); [Realm Fan-outs](#realm-fan-outs); and, for step 4.1, [a stuck
Transfer](character-transfer.md#a-stuck-transfer), which adds no publish order.

### Realm projection outbox removal

The Realm Shard sends Groups, guilds, memberships, profiles and Package guild invitations to World
Shards as [Peer Reports](architecture.md#peer-reports). This release is publish A of [ADR 0010
decision 6](adr/0010-peer-call-channel.md#6-upgrade-keep-drain-drop) for the tables below. It writes
nothing new to them and keeps `idc_world_party_update`, `idc_world_guild_update`, their result
reducers and their retry reducers, so rows queued before the publish still deliver and resend as
before. A resent snapshot is older than the reports that followed it, and the receivers' revision
fences ignore what it would undo. `game_character_profiles` and its retry table carried World
Shards' profile changes too until [Profile outbox removal](#profile-outbox-removal).

On a split Realm, a Realm Shard on publish A reports to a World Shard on the older Module through
`idc_peer_report`, which that Module lacks. Each report is Undelivered and is rebuilt every 30
seconds at most, so that World Shard sees no Group, guild or profile change until it is published.
Publish World Shards and the Realm Shard together. A Realm Shard on the older Module still reaches
a World Shard on publish A through the kept receivers.

The publish also builds a `replay_order` index on `game_guild`, `game_party_character`,
`game_character_directory`, `game_character_profile`, `game_guild_projection` and
`game_guild_membership_projection`. An added index disconnects no client, but each build reads its
whole table during the publish.

A World Shard skips Group events at or below the newest one it applied from each Realm Shard
(`game_peer_report_seen_event`). Group event ids come from the Realm Shard's `game_group_event`
sequence, so clearing a Realm Shard under the same identity, or restoring it from an older backup
(which also [breaks its delivery streams](#restoring-a-shard-of-a-split-realm)), restarts its ids
below that mark, and its World Shards skip its events in silence until the ids
pass it. The revision fences of Group, guild and profile projections break the same way. Clear a
Realm Shard only together with its World Shards' projections and `game_peer_report_seen_event`.

Publish B deletes the four tables and their reducers. Before it, run on every Shard:

```sql
SELECT COUNT(*) AS n FROM game_world_party_update;
SELECT COUNT(*) AS n FROM game_party_projection_retry;
SELECT COUNT(*) AS n FROM game_world_guild_update;
SELECT COUNT(*) AS n FROM game_guild_projection_retry;
```

Each must return 0, and every Shard must already run publish A, because an older Module still writes
these tables. On a Shard that ever held a Shard role, also check the delivery streams of the two
outboxes as [Removing a table](#removing-a-table) says. Publish B is client-breaking: publish it as a
planned update with gameplay closed. A Shard that never held a Shard role never wrote these tables,
so there publish A and publish B may be one publish.

### Presence outbox removal

World Shards report Character presence, guild facts and Package presence to the Realm Shard as
Character facts in [Peer Reports](architecture.md#peer-reports). This release is publish A of [ADR
0010 decision 6](adr/0010-peer-call-channel.md#6-upgrade-keep-drain-drop) for
`game_party_presence` and `game_realm_guild_presence`. It writes nothing new to them and keeps
`idc_party_presence` and `idc_realm_guild_presence`, so rows queued before the publish still
deliver; neither outbox has a result reducer or a retry table. It also stops sending the Package
Group presence command (opcode zero, `Action::Presence`, in `game_realm_party_command`) and the
Package guild Request without an action (in `game_peer_call`); the Realm Shard keeps applying both,
so queued ones still land. Their handling can go in a release after every Shard runs this one and
neither queue holds such a row: `SELECT COUNT(*) AS n FROM game_realm_party_command` and `SELECT
COUNT(*) AS n FROM game_peer_call` return 0 on every World Shard, and `game_peer_call_retry` holds
no Package guild call. The `Action::Presence` variant stays, because removing it renumbers the
variants after it. The publish adds `game_character_fact_report` and
`game_character_guild_fact_report`, which disconnect no client.

On a split Realm, a World Shard on publish A reports to a Realm Shard on the older Module through
the report kind `CharacterFacts`, which that Module cannot decode. Each report is Undelivered and is
rebuilt every 30 seconds at most, so the Realm Shard sees no presence from that World Shard until it
is published. Publish all Shards together.

Publish B deletes the two outboxes and their receivers. Before it, run on every Shard:

```sql
SELECT COUNT(*) AS n FROM game_party_presence;
SELECT COUNT(*) AS n FROM game_realm_guild_presence;
```

Each must return 0, and every Shard must already run publish A. On a Shard that ever held a Shard
role, also check the delivery streams of the two outboxes as [Removing a table](#removing-a-table)
says. Publish B is client-breaking: publish it as a planned update with gameplay closed. A Shard that
never held a Shard role never wrote these tables, so there publish A and publish B may be one
publish.

### Profile outbox removal

World Shards send their Character profile changes, and the profiles of a full report with its
completeness marker, as [Peer Calls](architecture.md#peer-calls) of the Character profiles kind.
Since Peer Reports, the Realm Shard no longer sends profiles through `game_character_profiles`, so
this release is publish A of [ADR 0010 decision
6](adr/0010-peer-call-channel.md#6-upgrade-keep-drain-drop) for that outbox and its retry table in
both directions. It writes nothing new to them and keeps `idc_character_profiles`, its bare-list
decode, `character_profiles_answered` and `retry_character_profiles`, so rows queued before the
publish still deliver and resend as before. A refused or undelivered profile call resends 1 s after
its first failure, doubling to 30 s, while its target is a Peer Shard; before, it resent every
second. The publish adds the private table `game_unconfirmed_deletion` and changes no existing
table, so it disconnects no client.

On a split Realm, a World Shard on publish A sends profile changes through `idc_peer_call` with a
kind the Realm Shard on the older Module cannot decode, so they are Undelivered and resend until
the Realm Shard is published. Creation and deletion from the character-select screen do not wait:
they reach the Realm Shard through `idc_selection_result`'s directory changes. What waits is the
profile itself: cross-Shard lookups of new or deleted Characters (whispers, invites and mail by
name), a creation whose character-select request timed out, a newly added World Shard's names
becoming ready, and names freed by deletions outside the character-select screen. Publish the Realm
Shard and its World Shards together.

A World Shard keeps each deletion it reports in `game_unconfirmed_deletion` until the Realm Shard
accepts it, and every full report (`operator_report_character_profiles` on the World Shard)
carries those deletions again, so an abandoned profile call loses none.

Publish B deletes the outbox, its retry table, its receiver with the bare-list decode, and the two
reducers. Before it, run on every Shard:

```sql
SELECT COUNT(*) AS n FROM game_character_profiles;
SELECT COUNT(*) AS n FROM game_character_profiles_retry;
```

Each must return 0, and every Shard must already run publish A of this release and of [Realm
projection outbox removal](#realm-projection-outbox-removal). A row of
`game_character_profiles_retry` that a refusal will never let land, such as a profile whose name
conflicts, resends the same payload every second: fixing the name does not change it. List the
waiting resends on each World Shard:

```sql
SELECT id, scheduled_at FROM game_character_profiles_retry;
```

Give one up with `operator_abandon_profiles_retry(id)` on its World Shard, which keeps its deletions
in `game_unconfirmed_deletion`, then run `operator_report_character_profiles` there to send the
current profiles. A Realm Shard refuses it, since only a World Shard's full report sends kept
deletions again. On a Shard that ever held a Shard role, also check the outbox's delivery streams as
[Removing a table](#removing-a-table) says. Publish B is client-breaking: publish it as a planned
update with gameplay closed.

### Mail outbox removal

Mail between Shards travels as [Peer Calls](architecture.md#peer-calls) of the Mail kind (12).
This release is publish A of [ADR 0010 decision
6](adr/0010-peer-call-channel.md#6-upgrade-keep-drain-drop) for `game_mail_forward`: it writes
nothing new to it and keeps `idc_mail_receive` and `mail_forward_answered`, so a parcel queued
before the publish still delivers, and a refused one waits in `game_mail_forward_retry` and routes
again through the channel. That retry table stays: it is where a parcel waits to route. The publish
adds and removes no table and changes no column, so it disconnects no client.

On a split Realm, a Shard on publish A sends parcels with a kind that a Shard on the older Module
cannot decode, so they are Undelivered and wait in `game_mail_forward_retry`, routing again every
1 s to 30 s until that Shard is published. No Mail is lost or duplicated, but Mail between Shards waits
until every Shard runs publish A. Publish the Realm Shard and its World Shards together.

Publish B deletes `game_mail_forward`, `idc_mail_receive` and `mail_forward_answered`. Before it,
run on every Shard:

```sql
SELECT COUNT(*) AS n FROM game_mail_forward;
```

It must return 0, and every Shard must already run publish A. On a Shard that ever held a Shard
role, also check the outbox's delivery streams as [Removing a table](#removing-a-table) says.
Publish B is client-breaking: batch it with the other step drops, with gameplay closed.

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
(9). This release is publish A of [ADR 0010 decision
6](adr/0010-peer-call-channel.md#6-upgrade-keep-drain-drop) for `game_realm_communication_request`,
`game_world_query` and `game_world_query_answer`: it writes nothing new to them and keeps
`idc_realm_communication`, `idc_world_query`, `idc_world_query_answer`,
`realm_communication_answered` and `world_query_answered`, so a request, query or answer queued
before the publish still completes. The publish adds the private table `game_realm_query_tally` and
changes no existing table, so it disconnects no client.

On a split Realm, a Shard on publish A sends requests, queries and answers with a kind that a Shard
on the older Module cannot decode. A request to an older Realm Shard is Undelivered and the player
sees the unavailable notification; a query to an older World Shard leaves that Shard out of the
reply; an answer to an older Realm Shard is lost, and that Shard's query fails at its deadline. Publish
the Realm Shard and its World Shards together.

Publish B deletes the three outboxes and their five reducers. Before it, run on every Shard:

```sql
SELECT COUNT(*) AS n FROM game_realm_communication_request;
SELECT COUNT(*) AS n FROM game_world_query;
SELECT COUNT(*) AS n FROM game_world_query_answer;
```

Each must return 0, and every Shard must already run publish A. On a Shard that ever held a Shard
role, also check the outboxes' delivery streams as [Removing a table](#removing-a-table) says.
Publish B is client-breaking: batch it with the other step drops, with gameplay closed.

### Instance outbox removal

Instance entry, admission, entry answers, resets and reset results travel as [Peer
Calls](architecture.md#peer-calls) of the Instance kind (11). This release is publish A of [ADR
0010 decision 6](adr/0010-peer-call-channel.md#6-upgrade-keep-drain-drop) for
`game_realm_instance_entry`, `game_world_instance_entry`, `game_instance_entry_answer`,
`game_world_instance_reset` and `game_instance_reset_result`: it writes nothing new to them and keeps
their five receivers and three result reducers, so a row queued before the publish still completes.
The publish adds and removes no table and changes no column, so it disconnects no client.

On a split Realm, a Shard on publish A sends Instance calls with a kind that a Shard on the older
Module cannot decode. An entry to an older Realm Shard is refused at once, an admission to an older
Instance host is refused, and a reset to an older target answers unavailable. The other way, a
newer Realm Shard and Instance host with an older World Shard: the admission's answer is
Undelivered and not resent, so the Character waits for the 60 s deadline and the host holds a lease
until the entry expires, and reset results to that World Shard are lost. Publish the Realm Shard
and its World Shards together.

Publish B deletes the five outboxes, their receivers and result reducers. Before it, run on every
Shard:

```sql
SELECT COUNT(*) AS n FROM game_realm_instance_entry;
SELECT COUNT(*) AS n FROM game_world_instance_entry;
SELECT COUNT(*) AS n FROM game_instance_entry_answer;
SELECT COUNT(*) AS n FROM game_world_instance_reset;
SELECT COUNT(*) AS n FROM game_instance_reset_result;
```

Each must return 0, and every Shard must already run publish A. On a Shard that ever held a Shard
role, also check the outboxes' delivery streams as [Removing a table](#removing-a-table) says.
Publish B is client-breaking: batch it with the other step drops, with gameplay closed.

### Realm Fan-outs

Realm chat lines and guild events that every member gets alike go as one `game_world_fan_out` row
per World Shard ([Fan-out](../CONTEXT.md#chat)) instead of one `game_world_delivery` row per
recipient. The publish adds four private tables (`game_realm_fan_out`, `game_world_fan_out`,
`game_realm_fan_out_retry`, `game_realm_fan_out_lane`) and the reducer `idc_world_fan_out`,
removes nothing, and disconnects no client. `game_world_delivery` and its receiver stay, for
replies to one Character and for rows queued before the publish, which still deliver.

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

A crossing Character's lines ([Parked Lines](../CONTEXT.md#chat)) change two payloads and add four
tables. The Fan-out payload gains a sequence number and a `parkable` flag, and `game_realm_fan_out`
gains `expires`, `sent` and `answered` and loses its per-row schedule, so a World Shard decodes only Fan-outs from a Realm Shard on the same Module:
the Fan-outs and the Parked Lines merge and publish together, and no Shard ever runs one without
the other. Peer Call kind 9 gains the `HandBack` message; a Realm Shard on an older Module refuses
it, and the line is lost for that one recipient, as it was before. The publish adds the private
tables `game_realm_handed_back`, `game_realm_fan_out_reaper`, `game_world_released_connection` and
`game_world_parked_line` with their scheduled reducers `recheck_handed_back`,
`reap_realm_fan_outs`, `forget_released_connection` and `expire_parked_line`, and disconnects no
client.

### Party outbox removal

Group requests, Realm chat lines, Meeting Stone requests, the first leg of an Instance reset and
Package Group commands travel as [Peer Calls](architecture.md#peer-calls) of the Party kind (7).
This release is publish A of [ADR 0010 decision
6](adr/0010-peer-call-channel.md#6-upgrade-keep-drain-drop) for `game_realm_party_command`: it
writes nothing new to it and keeps `idc_realm_party_command` and `realm_party_command_answered`,
so a command queued before the publish still completes and its player hears its result. No table
or column is added or removed, so the publish disconnects no client.

While Shards run different Modules on a split Realm:
- A World Shard on publish A sends with a kind that a Realm Shard on the older Module cannot
  decode. Its players hear "Party request unavailable" for every Group request and party or raid
  line, "Guild request unavailable" for guild and officer lines, and the Meeting Stone and Instance
  reset notices; a Package Group command is logged and dropped. Nothing is resent.
- A World Shard on the older Module still reaches a Realm Shard on publish A through the kept
  receiver, and its players see no change.

Publish the Realm Shard and its World Shards together, with gameplay closed:
`game_realm_party_command` and `game_peer_call` are two lanes, so a command still queued in the old
outbox (a kick) could land after a newer one sent as a Peer Call (an invite of the same Character),
and chat lines could reorder the same way.

This release completes ADR 0010 step 2, so publish B can drop every outbox that steps 2 and 3 drain in
one client-breaking publish, with gameplay closed. Before it, every Shard must run publish A of
every step, and each query below must return 0 on every Shard:

```sql
-- Step 2
SELECT COUNT(*) AS n FROM game_mail_forward;
SELECT COUNT(*) AS n FROM game_realm_communication_request;
SELECT COUNT(*) AS n FROM game_world_query;
SELECT COUNT(*) AS n FROM game_world_query_answer;
SELECT COUNT(*) AS n FROM game_realm_instance_entry;
SELECT COUNT(*) AS n FROM game_world_instance_entry;
SELECT COUNT(*) AS n FROM game_instance_entry_answer;
SELECT COUNT(*) AS n FROM game_world_instance_reset;
SELECT COUNT(*) AS n FROM game_instance_reset_result;
SELECT COUNT(*) AS n FROM game_realm_auction_request;
SELECT COUNT(*) AS n FROM game_world_auction_answer;
SELECT COUNT(*) AS n FROM game_realm_guild_command;
SELECT COUNT(*) AS n FROM game_realm_party_command;
-- Step 3
SELECT COUNT(*) AS n FROM game_world_party_update;
SELECT COUNT(*) AS n FROM game_party_projection_retry;
SELECT COUNT(*) AS n FROM game_world_guild_update;
SELECT COUNT(*) AS n FROM game_guild_projection_retry;
SELECT COUNT(*) AS n FROM game_party_presence;
SELECT COUNT(*) AS n FROM game_realm_guild_presence;
SELECT COUNT(*) AS n FROM game_character_profiles;
SELECT COUNT(*) AS n FROM game_character_profiles_retry;
```

Also, as their sections say: `game_auction_retry` holds no `Deliver` row ([Auction outbox
removal](#auction-outbox-removal)), and no `game_guild_transaction` row holds a refused Close or
Reconcile ([Guild outbox removal](#guild-outbox-removal)). `game_mail_forward_retry` stays: it is
where a parcel waits to route. On a Shard that ever held
a Shard role, check each dropped outbox's delivery streams as [Removing a table](#removing-a-table)
says. Publish B deletes these tables, their receivers (`idc_*`), their result reducers, and the
retry reducers that only drain them (`retry_party_projection`, `retry_guild_projection`,
`retry_character_profiles`), the Operator reducer `operator_abandon_profiles_retry`, and can drop
the `Deliver` variant of `game_auction_retry`.

### Guild outbox removal

Guild and petition commands travel as [Peer Calls](architecture.md#peer-calls) of the Guild kind
(8). This release is publish A of [ADR 0010 decision
6](adr/0010-peer-call-channel.md#6-upgrade-keep-drain-drop) for `game_realm_guild_command`: it
writes nothing new to it and keeps `idc_realm_guild_command` and its result reducer, so a command or
transaction queued before the publish still completes. A charter Close or Reconcile from before
the publish that the Realm Shard refused, waiting in `game_guild_transaction_retry`, is sent again
as a Guild call. If that send fails (the Realm Shard is not a Peer Shard, or the Character's facts
are gone), the row is deleted with an error log, and the Petition stays open on the Realm Shard
until the Character's next login reconciles its charters. No table or column is added or removed,
so the publish disconnects no client.

On a split Realm, a World Shard on publish A sends commands with a kind that a Realm Shard on the
older Module cannot decode: a command answers unavailable, a charter purchase or emblem refunds at
once, and a Close or Reconcile resends until the Realm Shard is published. Publish the Realm Shard
and its World Shards together, with gameplay closed: `game_realm_guild_command` and `game_peer_call`
are two lanes, so a command still queued in the old outbox could land after a newer one.

Publish B deletes the outbox and its two reducers. Before it, run on every Shard:

```sql
SELECT COUNT(*) AS n FROM game_realm_guild_command;
SELECT guid, call_id, operation, outcome FROM game_guild_transaction;
```

The first must return 0, and no transaction may hold a refused Close or Reconcile, which only a
Shard on the older Module writes. On a Shard that ever held a Shard role, also check the outbox's
delivery streams as [Removing a table](#removing-a-table) says. Publish B is client-breaking: batch
it with the other step drops, with gameplay closed.

### Auction outbox removal

Auction requests and answers travel as [Peer Calls](architecture.md#peer-calls) of the Auction
kind (10). This release is publish A of [ADR 0010 decision
6](adr/0010-peer-call-channel.md#6-upgrade-keep-drain-drop) for `game_realm_auction_request` and
`game_world_auction_answer`: it writes nothing new to them and keeps `idc_realm_auction_request`,
`idc_world_auction_answer` and their result reducers, so a request or answer queued before the
publish still completes. `game_auction_retry` stays for its `Settle` rows; nothing writes a
`Deliver` row any more, and one left runs as an Auction answer. The `Deliver` variant of its typed
column stays: removing a variant from a column type is publish B's change, once the table holds no
`Deliver` row. The publish adds the private table `game_auction_browse`, removes no table and
changes no column, so it disconnects no client.

On a split Realm, a World Shard on publish A sends requests with a kind that a Realm Shard on the
older Module cannot decode, so a bid or listing is Undelivered and refunds at once, and the player
sees the unavailable notification. A newer Realm Shard's answer to an older World Shard is
Undelivered and resends, with the transaction open and the Character pinned, until that World Shard
is published. Publish the Realm Shard and its World Shards together, with the auction houses idle.

Publish B deletes the two outboxes and their four reducers. Before it, run on every Shard:

```sql
SELECT COUNT(*) AS n FROM game_realm_auction_request;
SELECT COUNT(*) AS n FROM game_world_auction_answer;
SELECT id, retry FROM game_auction_retry;
```

The first two must return 0, the last must list no `Deliver` row, and every Shard must already run
publish A. On a Shard that ever held a Shard role, also check the outboxes' delivery streams as
[Removing a table](#removing-a-table) says. Publish B is client-breaking: batch it with the other
step drops, with gameplay closed.

#### A stranded auction transaction

A World Shard's `game_auction_transaction` row holds a bid, a deposit or a listed Item until the
Realm Shard's answer lands. The answer resends until it lands and cannot be abandoned, and a request
that fails refunds, so a row stays open for good only when the Realm Shard lost its database while
an auction call to or from it was unsettled: a request it had committed with its answer unsent, or
a request it never ran. The Character stays pinned: it cannot Transfer, change maps across Shards
or be deleted. Find such rows on the World Shard:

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

### Dismiss Pet migration

Spell effect 102 (Dismiss Pet) now imports as `E_DISMISS_PET` (code 0x2F), and a power drain of
happiness (effect 8, misc value 4) as `E_DRAIN_HAPPINESS` (code 0x31). Reimport the `spell` family
straight after the publish. Until then Dismiss Pet (2641) stays a scripted no-op: it drains no
happiness and dismisses no pet. The pet bar's dismiss no longer dismisses a Hunter pet, so until the
reimport a Hunter cannot dismiss one. `CastRefusalReason` gains `AlreadyHaveSummon` (code 35) and
`NoPet` (code 36), which the cast result reports as `SPELL_FAILED_ALREADY_HAVE_SUMMON` and
`SPELL_FAILED_NO_PET`. No table changes.

### Drunk value migration

`game_character` gains the END-appended column `drunk_value` with default 0, so every Character
starts sober. The private `game_drunk_sobering` table is new and starts empty. Spell effect 100 now
imports as `E_INEBRIATE` (code 0x2C); older spell rows keep it as `E_SCRIPTED`, so alcohol makes
no one drunk until a reimport of the `spell` family. No repair is needed.

`game_character` crosses in the Transfer blob. A Character row from an older source ends before
`drunk_value` and arrives sober. An older destination refuses the longer row, so update both Shards
before moving active World Sessions. `game_drunk_sobering` is a Character-owned table that is not
transported. A blob from an older source lacks it and imports with no rows; login on the
destination starts a new timer.

### Duel end migration

`game_duel.countdown_deadline_micros` now keeps the countdown's end once the Duel is active, as the
Duel's start; it used to reset to 0. No schema change, repair or reimport is needed. A Duel active
at the publish still holds 0, so it counts every negative Aura the opponent cast on a duelist as cast
after the start, and ending it removes them all. A Duel that ends before it starts removes none. A
duelist who teleports to another map or Instance after accepting now loses the Duel instead of
interrupting it.

### Dungeon run holder migration

`game_instance` gains the END-appended column `holder_guid` with default 0. 0 means that no
handover gave the run a holder, so every existing lease keeps its routing: a Group's run belongs
to its Group, and a solo run routes the Characters bound to it. A run gets a holder only when a
Group disbands around its last member or a leader change gives the old leader the Group's run. No
repair, respawn or `debug_repair_after_publish` step is needed. `game_instance` does not cross in
the Transfer blob. Code that inserts a `GameInstance`, such as a Package fixture, must set the
field; Packages pin a Core revision that has it.

### Enemy chain migration

No schema changes. The importer now writes vmangos target 6 with an `EffectChainTarget` above 1 as
`T_CHAIN_ENEMY` (6), so Chain Lightning, Multi-Shot and the other source chains jump to more
enemies. The melee chains Druid Swipe, Holy Cleave 18819, Strong Cleave 8255 and Sundering Cleave
25174 are cast Spells, not queued strikes, so they also jump. Until you reimport `spell`, they keep
`T_TARGET_ENEMY` and hit the selected unit alone. Reimport `spell` from this revision before play
resumes. A queued strike, such as Cleave 845 and most creature Cleaves, still imports as
`T_TARGET_ENEMY` with its chain count, which it has had since earlier imports, so its swing reaches
its chain units at publish without the reimport. A Package Delta emitted from an older Base Snapshot
writes these effects with target 1; emit it again from a Base Snapshot of this revision.

These changes apply at publish, without the reimport. A cast's SMSG_SPELL_GO lists every unit its
effects reached, each as hit or with its miss, instead of the selected unit alone. Each unit other
than the selected one gets its own damage and heal log, so an instant area spell now logs the damage
it deals every unit. A queued strike's GO lists its victim and every chain unit, and each chain
unit gets its own hit roll, damage log, threat and procs.

### Equipment display migration

`game_character` gains the END-appended column `hide_equipment_flags` with default 0, and
`game_corpse` gains `guild_id` (default 0), `hide_equipment_flags` (default 0) and `worn_items`
(default none). Every Character starts with its helm and cloak shown. A Corpse made before the
publish keeps no guild, no hidden gear and no worn items in its CREATE; a Character that releases
after the publish gets them. A Character Transfer row from a Shard before the publish arrives with
everything shown, and an older destination refuses the longer row, so update both Shards before you
move a Character. No repair is needed. Package Deltas do not read these columns. The reducer
`migrate_character` takes a new last argument, `hide_equipment_flags`, so use the Character Migration
tool from the same revision as the Module; a plan file written before it still reads.

### Friend or foe cast migration

The spell import writes the dummy effect of Holy Shock (20473, 20929, 20930) as
`E_CAST_FRIEND_OR_FOE` (code 0x30) with target `T_TARGET_ANY`: `trigger_spell` is the heal spell
for a friend and `p0` (`P_SPELL_ID`) the damage spell for any other target. Reimport the `spell`
family straight after the publish. Until then those effects stay scripted no-ops and Holy Shock
casts nothing. The spells.script finding no longer lists these three spells. No table changes.

### Gossip greeting migration

`game_gossip_greeting` (a creature entry's conditional greetings) and
`game_gossip_menu_profile_greeting` (a menu profile's) are new public tables and start empty. No
existing table, reducer argument or Package band changes, and no Package builds or reads either
table. A publish alone changes nothing a player sees: with no rows every greeting stays the last
unconditional text. Reimport the `gossip` family to populate an existing Realm; a rerun writes the
same rows.

### Ground Area Aura migration

A plain Module publish adds the private `game_ground_area_aura` and `game_ground_area_pass` tables,
which start empty, and END-appends `game_creature_defense.immune_to_area`, default false.
`game_ground_area` keeps its columns; `school_mask`, `period_ms` and `next_tick_micros` are now
unread. Publish through a planned update; development reload requires an unchanged schema. Then run
`debug_repair_after_publish`. It arms the Ground Area pass at its new 100 ms interval, and it
rewrites each `game_spell_effect` row of the kind `E_PERSISTENT_AREA` (0x1B) to the periodic damage
Aura `A_PERIODIC_DAMAGE` with a Ground Area target: `T_SELF` becomes `T_GROUND_AREA_AT_CASTER` (16)
and any other target `T_GROUND_AREA` (15). A reimport writes the same rows.
[Ground Areas](schema.md#ground-areas) gives the rule.

The Module reads an `E_PERSISTENT_AREA` row as the row the repair writes, so a damaging area works
between the publish and the repair: a new cast places its area, and a Ground Area alive at the
publish keeps its row, gives its Aura with the stored `amount` to the units inside at the next pass
and ends at its stored expiry. An Aura of an area that is not channelled starts its period at that
pass, so a unit can lose one tick. Until the repair arms the pass again, a pass that was already
armed keeps its 500 ms interval.

Reimport `spell` from this revision before play resumes. Every source effect 27 then imports as an
Aura effect with a Ground Area target, and an effect 27 aimed at enemies makes its spell negative.
Until the reimport, an effect 27 without periodic damage, such as Hurricane's attack speed slow,
Frost Trap Aura and Flare, and Explosive Trap Effect keep the old shape: an Aura on each enemy
inside when the cast lands, and no DynamicObject. A Package Delta emitted from an older Base
Snapshot writes the old shape; emit it again from a Base Snapshot of this revision. An Operator
Content edit now accepts effect targets up to 16.

Reimport `creatures` to fill `immune_to_area` from vmangos `creature_template.immunity_flags` bit
0x01. Until then no creature but a totem is immune to area spells, as before.

These changes apply at publish, without a reimport. The tick of a Ground Area is the tick of an
Aura on the unit: the client gets SMSG_PERIODICAURALOG in place of SMSG_SPELLNONMELEEDAMAGELOG and
shows the debuff, and a unit that is immune gets no Aura and no immune log. Two overlapping areas
of one caster and spell tick a unit once, not twice. A Character's area passes over a unit out of
line of sight of its centre, and every area passes over a Character in godmode. An area whose
spell has no threat attribute enters combat with a unit when it reaches the unit, not at its first
tick. Periodic damage of two ranks of one spell chain from two casters now coexists on a unit, for
any Aura.

### Group join reset migration

The private `game_group_join_reset` table is new and starts empty. It is a Character-owned table
whose Transfer arm carries one row: the membership revision the source applied to the Character. A
blob from an older source lacks the table; the destination keeps any marker it holds and resets
nothing on that import. An older destination refuses a blob that names the table, so update every
World Shard before moving active World Sessions. A dungeon admission request gains the source's
Group at queue time. An older Instance Shard ignores it, and a request from an older source decodes
without it and keeps the carried binding. No repair or `debug_repair_after_publish` step is needed.

### Health leech migration

A `SPELL_AURA_PERIODIC_LEECH` effect's `p1` now keeps its `EffectMultipleValue` in hundredths, and the
Module reads it to heal the caster on each tick. No schema changes. Reimport `spell`, then call
`debug_repair_after_publish` to copy the new `p1` to live leech Auras (`spell/repair.rs` copies
`effect.p1` onto them). Until the reimport, every leech effect keeps `p1` 0 and ticks as plain periodic
damage that heals nothing, as before.

### Honor migration

`game_character_honor` and `game_honor_damage` are new private Character-owned tables, and
`game_honor_roll_schedule` is a new private interval schedule. `game_creature_template` gains the
END-appended columns `civilian` and `racial_leader`, default false, and `BuyRefusal` gains
`HonorRank`. SpacetimeDB 2.14 disconnects every client when a publish adds a column, so this
publish ends every World Session; publish with gameplay closed. Then call
`debug_repair_after_publish`, which arms the honor roll; without it no day or week ever rolls.

Reimport the `creatures` family: until then no template is a civilian or a racial leader, so no
kill is a Dishonorable Kill and a leader's death pays no honor. Honorless Target needs Spell 2479
from the `spell` family, which an imported Realm already holds; without the Spell a teleport logs
the refusal and casts nothing. Every Character starts with no honor, so an item or a vendor sale that
asks for an Honor Rank stays refused until a Character earns one. The first weekly pass runs within
a minute after the first 00:00 UTC that begins a Wednesday.

The combo point VALUES update now carries the highest Honor Rank in byte 3 of `PLAYER_FIELD_BYTES`.
The creature query answers with the template's `civilian` and `racial_leader`. Package Deltas may
claim the two template columns; one that omits them keeps the defaults. The Operator Content API
does not carry them, so a created template has neither and an update keeps the template's own.
Direct SQL INSERTs may omit them; shared import SQL defaults fill older inserts. The Source
Profile now approves `creature_template.civilian` and `racial_leader`.

A Character Transfer carries `game_character_honor`. A blob from a Shard before the publish has
none, and the Character arrives without honor, so update both Shards before you move a Character.
A Shard of a split Realm closes each week but awards and decays no rank points; see
[Honor](schema.md#honor-modulesrchonor).

### Hunter pet Aura migration

The private Character-owned `game_hunter_pet_aura` table is new and starts empty. A pet dismissed
before the publish has no saved Auras, so Call Pet brings it back without them. Every creature,
pet or other owned unit now loses its Auras and its own channel when it leaves the world. Publish
through a planned update.

An older Module left the Aura rows of each unit it removed alive: a pet that was dismissed or left,
a tamed creature, and a creature that EventAI or a Package apply despawned. A row that never
expires comes back when the spawn respawns under the same guid, and the owner's next pet inherits a
pet's rows. `debug_repair_after_publish` sheds every Aura whose unit is neither a Character nor in
the world, and its log counts them as Auras of absent units. It is owed after this publish as after
every publish; until it runs, those rows stay.

`game_hunter_pet_aura` keeps each saved Aura as a BSATN `Aura` row. When `game_aura` gains a
column, a saved row from before that publish no longer decodes: the next build of its pet drops it
and logs a warning, so a dismissed Hunter pet comes back without that Aura. Name that loss in the
new column's migration section. The unit test `a_saved_aura_row_round_trips_every_aura_field` in
`module/src/creatures/hunter_pet_aura.rs` names every `Aura` field, so a new one fails to compile
there until you have read this.

`game_hunter_pet_aura` crosses in the Transfer blob, and a blob without it arrives with no saved
Auras. An older destination refuses the new manifest before it applies any row, so update both
Shards before moving Hunters.

### Hunter pet presence migration

`game_hunter_pet` gains the END-appended columns `presence`, `display_id`, `saved_health` and
`saved_power`, each with default 0. Every existing row reads as dismissed with no saved model or
vitals. A pet live at the publish stays live; after its owner logs out it does not return at the
next login, and Call Pet brings it back. Its first build stores the model it gets.

Spell effect 109 (Revive Pet) now imports as `E_REVIVE_PET` (code 0x2E). Reimport the `spell`
family straight after the publish. Until then Revive Pet stays a scripted no-op, so a tame replaces
a dead pet instead of being refused; it is refused again once the reimport writes `E_REVIVE_PET`
for spell 982.

`game_hunter_pet` crossed in the Transfer blob under the `game_hunter_pet@presence-1` tag until
the [Hunter pet stable migration](#hunter-pet-stable-migration). An untagged row from an older
source arrives dismissed with no saved model or vitals. An older destination refuses the tag before
it applies any row, so update both Shards before moving Hunters.

### Hunter pet stable migration

`game_hunter_pet` gains the END-appended column `stable_slot`, default 0. Every existing row is a
Current Pet, which is what 0 means, so no repair is needed. The private Character-owned
`game_character_stable` table is new and starts empty, so no Character has bought a stable slot.
Publish through a planned update.

A new tame now takes its `pet_id` from the GUID Range instead of the owner's guid, so a stabled pet
and the next tame never share a number. Existing pets keep the owner's guid.

`game_hunter_pet` now crosses in the Transfer blob under the `game_hunter_pet@stable-slot-1` tag. A
`game_hunter_pet@presence-1` or untagged row from an older source arrives as the Current Pet, and a
blob without `game_character_stable` arrives with no bought slots. An older destination refuses the
new tag and manifest before it applies any row, so update both Shards before moving Hunters.

### DynamicObject AOI migration

The native runtime adds a map, Instance and `cell` index to `game_dynamic_object`. Its new `cell`
column defaults to zero, which is a valid cell. After you publish this schema to an existing Shard,
call `debug_backfill_cell_ids` as the Operator before you open the native listeners. It restamps
DynamicObjects and reconciles their AOI Grants. New ground effects stamp their cell on insertion;
expiry removes the DynamicObject and its Grants in the same transaction.

### Item spell charge migration

`game_item_template` gains `spellcharges_1` to `spellcharges_5`, end-appended with default 0. The
private `game_item_spell_charges` table is new and starts empty, and `CastRefusalReason` gains the
append-only code 32. Shared import SQL defaults fill older inserts.

An item cast now uses up its item only when an expendable spell, one with negative charges, spends
its last charge, and only after the cast's `SMSG_SPELL_GO` and effects. Between the publish and the
reimport every template has zero charges, so no item cast uses up its item: potions, food,
bandages, scrolls and soulstones last for ever. Reimport the `items` family before players can
reach the Realm. A Shard that keeps the fixture items its `init` seeded has Tough Jerky at zero
charges until it is recreated. The Operator Content API and Package Deltas do not carry the
columns, so a created item has no charges, is never used up and an update keeps them.

Trade and buyback keep an item's spent charges. Mail and the Auction House refuse an item with
spent charges, as they refuse an opened item, until their rows can carry the charges.

`game_item_spell_charges` is a Character-owned Transfer table. A blob from an older source lacks it
and imports with no rows; an older Shard has spent no charges. An older destination refuses the new
manifest, so update both Shards before moving active World Sessions.

### Item use requirement migration

`game_item_template` gains `required_spell` and `required_honor_rank`, end-appended with default 0,
and `ItemRefusal` gains `CantEquipRank` and `NoChargesRemain`. Shared import SQL defaults fill older
inserts. Between the publish and the reimport every template has both at zero, so no item asks for
a spell or an honor rank. Reimport the `items` family before players can reach the Realm. An item
with a required honor rank above 0 is refused until the Character has held that Honor Rank
([Honor migration](#honor-migration)). The Operator Content API and Package Deltas do not carry
the columns, so a created item needs neither and an update keeps them.

An item's client charges now come from the template: the item query carries the `spellcharges` of
each slot that has a spell, and an item's create carries the first `ITEM_FIELD_SPELL_CHARGES` word
with the charges it has left. A later word follows in a VALUES update only when it is not zero, and
spending a charge updates the words it changes. An older client session sees the new words after
its next login. The importer sets a `required_spell` that names no imported spell to 0, as vmangos
does.

### Item slot index migration

`game_item_instance` gains a `by_owner_slot` index on `owner_guid` and `slot`. The planner adds it
(`AddIndex`): SpacetimeDB builds it over the existing rows during the publish, rewrites no row and
disconnects no client. Publish through a planned update; development reload requires an unchanged
schema. No repair or reimport is needed beyond `debug_repair_after_publish`.

### Melee swing check migration

`game_melee_attack` gains the END-appended column `swing_check_ms`, default 0, and a
`by_swing_check` index. It holds the Realm Clock ms from which the melee tick resolves the row,
and 0 means the next tick. Every live row is therefore resolved on the first tick after the
publish and restamped with its next due hand, so no repair or reimport is needed. The table is
public: a client that decodes its rows by position sees one more column.

`game_character_regeneration` gains a `by_next_tick` index, which SpacetimeDB builds in the
publish. A Character with nothing to regenerate now parks its deadline at `u64::MAX - 2000` plus
its two-second grid phase. The row layout is unchanged, so Transfer carries it as before. An older
destination reads a parked deadline as one stamped before a clock step back and resets it to the
current time.

A test or script that forces a swing with `UPDATE game_melee_attack SET last_swing_ms = 1` must
also set `swing_check_ms = 0`; otherwise the swing waits for the stored check. A Character's swing
also waits for its Swing Clock, so it also runs
`DELETE FROM game_swing_clock WHERE character_guid = <guid>`. Durable tests call
`Standalone::force_melee_swing`, which runs both. Stopping and starting an attack does not make a
swing due: a test that attacks again after a stop advances the virtual clock past the swing.

### Swing Clock migration

The publish adds the private table `game_swing_clock`; adding a table disconnects no client, and
no repair or reimport is needed. It starts empty, so a Character that stops or switches its attack
in the first seconds after the publish may swing once early, as every attack could before. A
Character Transfer does not carry its rows: the first swing after arrival is due at once.

### Leave world migration

`game_pending_spell_impact` gains a `by_caster` index on `caster_guid`. SpacetimeDB builds it in
the publish; no reimport or repair is needed. From the publish on, a unit that changes map or
Instance or leaves the world drops its travelling spells and sheds each single-target Aura it cast
on another unit or another unit cast on it. A single-target Aura left on a unit by an earlier
departure stays until it expires or is removed.

### Party area Aura migration

A plain Module publish adds the private `game_area_aura_source` and `game_area_aura_copy` tables,
which start empty. Publish through a planned update; development reload requires an unchanged
schema. Then run `debug_repair_after_publish`: it records every party and pet area Aura a unit holds
of its own as a source, so its copies reach the Subgroup at the next Aura pass. That pass drops a
source whose caster is not in the world, and the caster's world entry records it again. Until the
repair, such an Aura stays on its caster alone.

Reimport `spell` to set `CAST_FLAG_PET_AREA_AURA` (0x0100_0000) on the effect 119 spells, such as
Spirit Bond, Soul Link and Master Demonologist. Until that reimport they carry only
`CAST_FLAG_AREA_AURA` and spread to the owner's Subgroup like a party Aura, instead of reaching the
owner alone. [Area Auras](schema.md#area-auras) gives the rule.

### Pet autocast migration

`game_pet_autocast` is a new private table that starts empty. No stored column and no reducer
argument changes, and the Native Host does not decode it. Adding a table disconnects no client.
No import, repair or `debug_repair_after_publish` step is needed: a pet that is out at the
publish gets its row at the next sense tick of the creature cycle, within 4 s, and every later
build of a pet writes one.

From the publish on, a pet considers its autocast at the first creature cycle firing after it
can cast again, where it did so once per 4 s sense tick. An Imp casts Firebolt back to back, and
Torment and Bite go out when their cooldowns end. A pet order now acts at the request: Follow and
Passive end the pet's attack and interrupt its cast, and an Attack order gives the pet its victim
at once, where each waited for the sense tick ([schema](schema.md#pet-autocast)).

### Pet learn migration

Spell effect 36 aimed at the caster's pet (implicit target 5: grimoires and the pet spells of Dash,
Dive and Prowl) imports as `E_SCRIPTED` with target `T_CASTER_PET` (8), a value only the importer
writes. Since the [pet target migration](#pet-target-migration), every other effect aimed at the pet
that imports as `E_SCRIPTED` has the same pair, such as Dark Pact, Demonic Sacrifice, Soul Link,
Eyes of the Beast, Mana Funnel and the happiness drain of Dismiss Pet. The pair with a trigger
spell marks a pet learn. In Spell.dbc and the vmangos `spell_template` rows up to build 5875, no
such effect other than 36 has a trigger spell. The only other effects aimed at the pet with one are
the proc-trigger Auras of Intimidation and Spirit Bond, which import as `A_PROC_TRIGGER`. A Package
row that adds a scripted effect aimed at the pet with a trigger spell is read as a pet learn. Like
vmangos, trainers and the `--trainer` import offer the wrapper and resolve its level,
known state and previous rank from its trigger spell. Trainers read an `E_SCRIPTED` effect with a
trigger spell as a learn effect only when its target is `T_SCRIPTED` (rows imported before
`E_LEARN_SPELL`) or `T_CASTER_PET`; any other `E_SCRIPTED` effect is no longer a learn effect. A
spell row imported before `E_LEARN_SPELL` whose effect 36 had implicit target 1 stored `T_SELF` and
stops teaching until the `spell` reimport. No publish or repair is needed.

No vmangos trainer offers a pet-learn wrapper. A pet trainer offers a wrapper such as 15147 (Growl
Rank 3) whose effect 36 aims at the buyer, so the Character learns 14923, the Beast Training spell
that later teaches the pet; that buy is unchanged. A trainer row that offers a pet-learn wrapper
directly, such as one a Package adds, is refused with `TrainerRefusal::Unavailable` and takes no
money: vmangos casts a wrapper whose SpellVisual is not 222 from the trainer NPC, which has no pet,
so the cast fails. The refusal needs the `spell` reimport: a row imported before #1222 stores the
wrapper as `E_SCRIPTED` with `T_SCRIPTED`, which looks like an ordinary learn row.

### Pet spell migration

`game_pet_bar`, `game_pet_create_spell` and `game_pet_level_stats` are new private tables, and no
existing table changes. Adding tables disconnects every client, so the publish ends every World
Session; no repair is needed. Import the `pets` family after the publish
([data ingestion](data-ingestion.md#full-source-import)). Until then a pet knows no spell, its bar
holds only the command and reaction buttons, and a summoned pet keeps its template's level,
health and mana. A pet built before the import stores a bar without spells and learns its entry's
create spells at its first build after it.

A Character's pet no longer casts through the creature cast pass, so the spell
`game_creature_cast` holds for its entry is neither cast nor listed in SMSG_PET_SPELLS. A Hunter
pet now shows a focus pool of 100 and a summoned pet its mana, and both pay spell costs.
`game_hunter_pet.saved_power` is retired: nothing writes or reads it, and a Hunter pet returns with
full focus, as vmangos `Pet::LoadPetFromDB` leaves it. A summoned pet now takes its owner's
faction at its build, as a Hunter pet already did.

A pet's cooldowns are `game_spell_cd` rows under its owner's pet GUID. `game_pet_bar.last_out`
marks the pet they belong to, so the first build of each pet after the publish finds no marked bar
and deletes the cooldowns under that GUID.

`import-world.sh` fails below 330 `game_pet_create_spell` rows or 470 `game_pet_level_stats` rows
([floors](../importer/manifests/vmangos-floors.md)).

`game_pet_bar` is Character-owned and crosses in the Transfer blob with fresh keys. A blob from an
older Shard has no bars, so each pet takes a new bar with its create spells at its next build.

### Pet target migration

Reimport `spell` to aim every effect with implicit target 5 at `T_CASTER_PET`, so Health Funnel,
Mend Pet, Bestial Wrath and the other spells aimed at the caster's pet reach the pet and are refused
without one. Until that reimport those effects keep `T_SCRIPTED` and land on the selected unit or
the caster, as before. Dismiss Pet keeps its Gate on older rows. No schema change, publish or repair
is needed.

### PvP Flag persistence migration

`game_character` gains the END-appended columns `pvp_flagged` and `pvp_desired`, default false. A
Character online at the publish keeps its live PvP Flag and `PVP_DESIRED`, and its next save records
them. A Character offline at the publish logs in unflagged, as before. A Character Transfer row from
a Shard before the publish arrives unflagged, and an older destination refuses the longer row, so
update both Shards before you move a Character. No repair or reimport is needed. Package Deltas do
not read these columns. The `migrate_character` argument gains the fields `pvp_flagged` and
`pvp_desired`, so use the Character Migration tool from the same revision as the Module; a plan file
written before them still reads, as unflagged.

### Queued strike report migration

`game_spell_cast_event` and `game_spell_cast_event_live` gain `blocked_amount` and
`strike_swing_report`, end-appended with default 0. Only a queued strike's GO row writes them; every
other row keeps 0, which means no partial block and no swing report. Nothing reads stored rows, so
no repair or reimport is needed. The Native Host's delivery layouts do not change. An SDK client
that subscribes to `game_spell_cast_event_live` needs regenerated bindings to decode the new
columns.

### Ranged impact report migration

`game_ranged_impact_schedule` gains `resisted`, `blocked` and `absorbed`, end-appended with default
0. A shot launched before the update lands with all three at 0, which means no partial block,
resist report or absorb proc.
The table is transient and nothing stores it, so no repair or reimport is needed. Only a Spell row
whose `damage_class` is 3 (ranged) rolls a partial block for an Auto Shot or a cast ranged Weapon
Strike, and not one with `SPELL_ATTR_NO_ACTIVE_DEFENSE` or `SPELL_ATTR_EX3_COMPLETELY_BLOCKED`, so a
ranged shot with no imported Spell row never blocks.

### School power cost migration

Reimport `spell`, then call `debug_repair_after_publish` before play resumes. Source auras 73
(`SPELL_AURA_MOD_POWER_COST_SCHOOL`) and 72 (`SPELL_AURA_MOD_POWER_COST_SCHOOL_PCT`) now import as
`A_MOD_POWER_COST_FLAT` and `A_MOD_POWER_COST_PCT` with the school mask in `p0`, where they were
`A_INERT`. Until the reimport, Insight, Burst of Knowledge, the school Focus talents, Lucifron's
Curse and Spirit of Redemption leave spell costs unchanged, a held Insight is never spent, and the
client's power cost fields stay at 0. Repair copies the kind and school mask to stored Auras. No
table schema changes.

### Spell attributes migration

`game_spell.attributes_ex` holds the Spell.dbc AttributesEx. It is END-appended with default 0, so
no repair is needed. Publish through a planned update; development reload requires an unchanged
schema.

Until you reimport `spell`, every row has 0 and no immunity purges what it covers ([immunity
purge](schema.md#immunity-purge)): Will of the Forsaken leaves a fear on. Reimport `spell` from this
revision before play resumes. A Package Delta written before this revision has no `attributes_ex`, so
its new spells carry no AttributesEx bits. Emit the Package again from a Base Snapshot of this
revision, or set the field, before you apply it.

### Spell hit table migration

No schema changes. The importer sets the new `CAST_FLAG_LEVEL_SKILL` (0x0040_0000) on a melee or
ranged damage-class Spell that is neither combat range nor a weapon spell, such as Hammer of Wrath
or Blind. Such a Spell now rolls the Attack Table, and the flag makes it roll with the maximum skill
for the caster's level. Until you reimport the `spell` family, older rows have no flag, so these
Spells roll with the caster's weapon skill: a Paladin with no ranged weapon misses Hammer of Wrath
60% of the time. No repair is needed.

### Spell impact block migration

`game_pending_spell_impact`, `game_spell_impact_event` and `game_spell_impact_event_live` gain
`blocked`, end-appended with default 0. A travelling spell launched before the update lands with 0,
which means no partial block. The pending table is transient and nothing reads stored event rows,
so no repair or reimport is needed. Only a Spell row whose `damage_class` is 2 (melee) or 3
(ranged) rolls the partial block of an `E_DAMAGE` or `E_FINISHER_DAMAGE` effect, and not one with
`SPELL_ATTR_NO_ACTIVE_DEFENSE` or `SPELL_ATTR_EX3_COMPLETELY_BLOCKED`. The Native Host's delivery
layouts do not change. An SDK client that subscribes to `game_spell_impact_event_live` needs
regenerated bindings to decode the new column.

### Spell impact effects migration

`game_pending_spell_impact` gains `carries_damage` (default true), `effect_mask`, `level`,
`cast_target_guid` and `effect_0_points` to `effect_2_points` (default 0), END-appended. A travelling
spell launched before the update lands its damage alone, as before; its other effects already
applied in its cast. The table is private and transient, so no repair or reimport is needed, and the
Native Host's delivery layouts do not change. Publish through a planned update; development reload
requires an unchanged schema.

From this revision every effect of a travelling spell other than a Weapon Strike, Judgement or
finisher strike lands at impact ([spell travel](schema.md#spell-travel)), so Frostbolt's slow
arrives with its damage.

### Spell modifier charge migration

`game_pending_cast` gains `began_at_micros`, END-appended with default 0. A cast in flight at the
update completes with 0, so it spends no charged cast-time modifier, such as Nature's Grace, and
keeps it for the next cast. The table is private and transient, so no repair or reimport is needed,
and the Native Host's delivery layouts do not change. Publish through a planned update; development
reload requires an unchanged schema.

From this revision a cast pays its cost after its `SPELLMOD_COST` modifiers, so cost talents such as
Improved Heroic Strike and Frost Channeling lower what the server charges, as the client already
shows. A charged spell modifier, such as Clearcasting or Presence of Mind, is spent by the next
spell it changes.

### Spell power refund migration

No schema changes. The importer sets the new `CAST_FLAG_DISCOUNT_POWER_ON_MISS` (0x0080_0000) on a
Spell with `SPELL_ATTR_EX_DISCOUNT_POWER_ON_MISS`, such as Sinister Strike, Kick, Heroic Strike or
Mortal Strike. Such a Spell gives back 82% of its energy or rage cost when its target avoids it.
Until you reimport the `spell` family, older rows have no flag and keep the whole cost. No repair is
needed. A Package Delta emitted before this revision carries its new spells without the flag; emit
it again with this importer before you apply it.

The full block of a Spell with `SPELL_ATTR_EX3_COMPLETELY_BLOCKED` reads the stored
`attributes_ex_3`, so it needs no reimport.

### Spell travel migration

`game_spell.speed_yps` holds the source `speed`. It is END-appended with default 0, which means no
travel, so no repair is needed. Publish through a planned update; development reload requires an
unchanged schema.

Travel time now comes only from this column ([spell travel](schema.md#spell-travel)). At publish,
a melee ability with a range, such as Bloodthirst or Execute, stops travelling and lands in its
cast. Until you reimport `spell`, every row has speed 0: a travelling damage spell such as Fireball
also lands in its cast, and an Auto Shot, wand Shoot or cast ranged Weapon Strike such as Throw
lands in the next scheduler batch with no flight. Reimport `spell` from this revision before play
resumes.

A Package Delta written before this revision has no `speed_yps`, so its new spells do not travel.
Emit the Package again from a Base Snapshot of this revision, or set the field, before you apply it.

### Summoning ritual migration

The imported `game_gameobject_ritual` table and the private `game_summoning_ritual`,
`game_summoning_ritual_participant`, `game_summoning_ritual_schedule` and `game_summon_offer` tables
are new and start empty. `CastRefusalReason` gains the append-only code 33. Spell.dbc effects 50
and 85 import as the new `E_SUMMON_OBJECT` and `E_SUMMON_PLAYER` kinds; older spell rows keep them
as `E_SCRIPTED`. Ritual of Summoning places no portal until you reimport both the `spell` family and
the `gameobjects` family, which fills `game_gameobject_ritual`. No repair is needed.

### Combo finisher migration

`game_spell.max_duration_ms` and `game_spell_effect.points_per_combo` default to zero, and older
spell rows mark only Slice and Dice with `CAST_FLAG_COMBO_FINISHER`. Until spells are reimported,
the other finishers skip the combo-point Gate and keep their points, no finisher scales with combo
points, and Slice and Dice lasts its 6-second base. After you publish this schema to an existing
Shard, reimport spells with `--dbc` before play resumes.

### Self-cast refusal migration

Older spell rows lack `CAST_FLAG_REFUSES_SELF_CAST`. Until spells are reimported, a Character can
start a negative spell on itself, such as Fireball with itself selected, where vmangos refuses it with
`BAD_TARGETS`. After you publish this revision to an existing Shard, reimport the `spell` family before
play resumes.

### Chance on Hit migration

`game_item_template.spellppmrate_1` through `spellppmrate_5` default to zero, and older spell rows
lack `CAST_FLAG_WEAPON_PROCS`. Until both are reimported, every Chance on Hit rolls its spell's
proc chance, which is one proc per minute for most weapons, and only white swings roll it. After you
publish this schema to an existing Shard, reimport the `items` and `spell` families before play
resumes.

Enchantment Chance on Hit needs the combat-spell Stat Kind on `game_item_enchantment` rows and the
`game_enchant_proc_rate` table. Crusader, Fiery Weapon and the other combat-spell enchantments
never roll until you reimport the `items` family with `--dbc`. Fiery Weapon, Lifestealing and Icy
Chill roll at the wrong rate until you also reimport the `spellmeta` family.

Extra attacks need effect 19 imported as `E_ADD_EXTRA_ATTACKS`. Older spell rows keep it as
`E_SCRIPTED`, so Hand of Justice, Ironfoe and Sword Specialization grant nothing until you reimport
the `spell` family. The new `game_extra_attack` table starts empty and needs no repair.

### Passive creature combat migration

A plain Module publish adds the private `game_creature_combat_grid` table. It starts empty; the
next melee tick arms a grid check for existing threat with no creature victim. No SQL repair is
needed. Publish through a planned update; development reload requires an unchanged schema.

Passive creatures retain threat and combat without a victim. Their ordinary melee leash does not
expire this threat. The grid check uses the pinned Reference's default geometry, visibility distances
(100 yards outdoors, 170 in dungeons, 533 in battlegrounds) and 30-second activity interval. A grid
with no nearby Character or active creature enters evade and clears that combat. LyraCore keeps the
creature object loaded; this does not implement grid unloading or change vendor stock lifetime.

### Equip spell migration

The seven END-appended source fields on `game_spell` and five category overrides on
`game_item_template` default to zero. Reimport `spell` and `items` before play resumes so equip
effects retain their forms, visibility, duration and category cooldown rules.

Reimport `spell` after the passive visibility update to retain party and pet area-aura origins in
`game_spell.cast_flags`. The translated target alone cannot recover that distinction. After the
import, `debug_repair_after_publish` applies the current visibility rule to stored cast auras;
ordinary passive rows move to hidden slot 255 without losing their effects.

`game_spell_effect` END-appends `equip_supported` with a false default. Until the `spell`
reimport, equipment effects remain inert. That reimport also separates melee and ranged AP,
healing and spell crit, and marks source percentages for conversion to basis points after their
amount is rolled. Healing retains its school mask in `A_MOD_HEALING` for the existing flat
healing calculation. Flat school damage and damage shields no longer import as damage percentages
or absorbs. The complete admitted/inert type list and Item counts are in
[the equip aura support audit](schema.md#equip-aura-support).

The skill update needs a `spell` reimport to translate source auras 30 and 98 to `A_MOD_SKILL`.
After import, publish repair rebuilds stale equipment Auras and repairs existing cast and passive
Auras from their current definitions. It also repairs level-dependent skill caps. No skill table
columns change, and no earned current value is reset. A stored value of 5 cannot distinguish old
initialization from earned progress, so existing Characters keep it. A newly learned skill
starts at 1. Login and repair also add the rows of combat skills an existing Character knows
through a spell but never stored, such as starting Daggers, Bows or Wands, or learns from a
starting spell at login. Those rows start at the level cap, the value a missing row used to give.
Login applies the same rules and reconstructs both client bonus halves.

Before play resumes:

1. Publish the Module through a planned additive update.
2. Reimport `spell` and `items` with the updated importer.
3. Call `debug_repair_after_publish` after the imports.

A repair before reimport is safe; call it again after the imports. Each derived equip aura retains
its source definition locally. Repair keeps unchanged effects and rebuilds stale definitions,
including changed units, visibility and eligibility. It does not restart equip cooldowns or retain
duplicate effects. Changed finite equip effects restart their source duration during this explicit
repair. Unchanged aura identity and deadlines are preserved. Connected Characters and ghosts
receive the rebuilt state.

Repair also compares every ordinary cast Aura's frozen effect kind, parameters, units and cadence
with its imported definition, including offline and permanent rows. It removes missing definitions,
refreshes obsolete metadata, converts percentage units once and clears obsolete absorb capacity.
Aura writes notify connected clients and refresh their sheets. Existing cast magnitudes, stacks,
application times and remaining durations stay frozen, apart from the unit conversion. A legacy
Seal of Righteousness judgement marker restores a missing damage effect at its saved cast level
and deadline. School-modifier group repair keeps the source's stronger elixir or the newest
exclusive spell and removes conflicting saved holders without refreshing their deadlines. Buff and
debuff slots follow the current definition. Missing learned passives are restored without stacking
existing effects. No manual Aura cleanup or recast is required. Repeating repair is idempotent.
Unsupported cast modifiers retain ordinary Aura holders with inert numeric effects; this includes
the source types listed as inert in the equip audit. Flat school damage,
incoming school damage, incoming healing and school crit are active after the spell-power update.
Reimport `spell` to fill the six END-appended source equipment, attribute and damage-class fields
and derive missing coefficients. Equipment class defaults to -1 (unrestricted); the other new
columns default to zero. Reimport `items` to populate the zero-default END column
`game_item_template.damage_school` from `dmg_type1`. The zero-default END column
`game_ranged_impact_schedule.school` freezes the damage school at launch. Run publish repair
after reimport to refresh both cast and equip auras. The zero-default END column
`game_ground_area.effect_id` identifies each new ground effect's incoming coefficient. Older Package Deltas default to inert equip
effects; an author must supply a supported claim.

`game_world_entity` END-appends `sheet_ap_modifiers` and `sheet_ranged_ap_modifiers` with
zero defaults. These derived projections pack the positive signed-16 modifier in the low half
and the negative signed-16 modifier in the high half. Ranged base AP no longer includes these
modifiers. The final publish repair recomputes both projections for connected Characters; world
entry recomputes them for returning Characters. Neither column is Character-owned Transfer state.
Two further zero-default END columns, `sheet_ranged_dmg_min_fraction` and
`sheet_ranged_dmg_max_fraction`, retain fractional ranged damage for the wire. They leave the
existing integer columns intact. Publish repair recomputes them for connected Characters; world
entry recomputes them on login. Both fields are derived and do not cross Character Transfer.
The zero-default END field `sheet_ranged_crit_bp` keeps the ranged weapon's skill contribution
separate from melee crit. Publish repair and world entry refresh it; weapon skill writes refresh
the affected melee or ranged projection. It is also derived and does not cross Character Transfer.
The zero-default END fields `sheet_ap_multiplier` and `sheet_ranged_ap_multiplier` cache
UNIT_FIELD_ATTACK_POWER_MULTIPLIER and its ranged twin, the percent Auras' product minus 1. Publish
repair and world entry refresh them; they are derived and do not cross Character Transfer.
The spell importer now maps auras 166 and 167 (attack power percent, melee and ranged) to
`A_MOD_COMBAT` on the new `COMBAT_ATTACK_POWER_PCT` and `COMBAT_RANGED_ATTACK_POWER_PCT` fields.
Run `spell --dbc` again after publish so imported Spells carry them.
`sheet_ap_base` and `sheet_ranged_ap` keep their `u32` type and hold the bits of the signed base,
so SQL shows a negative base as a large number and the wire reads it as `i32`. Rows saved before
this change hold non-negative bases and need no migration.

`game_item_aura` and its finite-expiry schedule `game_item_aura_expiry` start empty.
`debug_repair_after_publish` reconciles equipment and refreshes the sheet of every online Character
without starting an equip cooldown, including passive effects on ghosts. Fresh login, reconnect,
resurrection and form changes also reconcile equipment. World entry restores passive effects
for a ghost. World exit removes derived equip Auras;
Transfer excludes them and world entry rebuilds them once. Ordinary Auras keep their published
row layout and Transfer codec.

Transfer now carries `game_spell_cd`, including an active equip cooldown. Old blobs that lack
this table import with no spell cooldown rows. An older destination refuses the new manifest.
Update both Shards before an active World Session crosses them. Keep a refused source Transfer
until both ends can import it. The Native Host delivery layouts are unchanged.

The category and category deadline on existing spell cooldown rows default to zero; their spell
deadlines stay unchanged. A pending cast's new category override defaults to `None`, which uses
the spell's category. New Item casts retain their Item category through completion. World entry
sends remaining spell and category cooldowns in `SMSG_INITIAL_SPELLS`.

### Damage shield migration

Reimport `spell`, then call `debug_repair_after_publish` before play resumes. Both cast and equip
Auras use the corrected shield kind. Repair clears obsolete absorb capacity and retains cast
amounts and application times. Repeated repair preserves unchanged equip effects.

### Regeneration migration

Reimport `spell`, then call `debug_repair_after_publish` before play resumes. Both cast and equip
Auras use the corrected MP5 and HP5 kinds. Repair stops obsolete periodic energize and heal ticks,
repairs Evocation's former 15% magnitude to the source 1500% spirit multiplier, and moves Anger
Management to 3/5 of its rage every three seconds. The remaining cast amounts and application times
stay frozen. Repeated repair preserves unchanged equip effects and does not add a second
regeneration contribution.

`game_character_regeneration` is a new empty private table. It needs no backfill. Transfer carries
its fractional health remainder and next tick deadline; older Transfer blobs start with neither.
Existing Characters use the two-second consumer without a recast or manual Aura cleanup. Rage decay
and energy keep their existing consumers.

### Temporary enchantment migration

Poisons, sharpening stones, weapon oils and shaman weapon spells need effect 54 imported as
`E_ENCHANT_ITEM_TEMPORARY`. Older spell rows keep it as `E_SCRIPTED`, so these items and spells
put nothing on the weapon until you reimport the `spell` family. Poisons have no charges until you
also reimport the `spellmeta` family, and a poison proc needs the combat-spell enchantment rows from
an `items` reimport with `--dbc`. The new `game_temporary_enchantment` table starts empty and needs
no repair.

### White melee catalogue migration

`game_crit_per_agility` and `game_creature_defense` start empty after a publish. Reimport the
`globals` and `creatures` families before play resumes; `debug_repair_after_publish` seeds warrior
levels 1 and 60 only on a Shard that never imported `globals`. Other class/level combinations need imported crit rates;
creatures need their no-parry, no-block and no-defense flags. Missing crit rates use the previous
crit calculation in combat and on the sheet, with one warning per Shard. This fallback does not
replace the globals reimport. Existing Character sheet values are refreshed on world entry,
equipment changes and weapon skill changes.

### Starting stack migration

`game_start_item.count` defaults to one. Until you reimport the `globals` family, a new Character
starts with one of each item: one throwing knife, one arrow or bullet, one piece of food. After you
publish this schema to an existing Shard, reimport `globals` before new Characters are created.

### Warrior stance migration

Warrior stances are now Forms: `A_SHAPESHIFT` Auras built from the new public `game_form` and
`game_form_spell` tables. The new public `game_spell_form` table holds the Forms each spell requires
or excludes. All three start empty. No `game_aura` column, Transfer codec or Native Host layout
changes. Stance and passive Auras travel with the other Auras; an older destination Module keeps an
`A_SHAPESHIFT` Aura as an inert Aura.

While `game_form` is empty, warriors behave as before Forms. A warrior enters the world with the
Battle Stance form byte and switches stances through the old `E_SET_STANCE` spell rows. No stance
passive applies, so Defensive Stance has no damage or threat change, and logout returns a warrior
to Battle Stance. Until `debug_repair_after_publish` runs, `game_spell_form` is empty too, so no
spell needs a stance.

Before play resumes:

1. Publish the Module through a planned additive update.
2. Call `debug_repair_after_publish`. It fills `game_spell_form` from each spell's `form_mask` and
   `form_exclude` where the spell has no rows.
3. Reimport `spell` with `--dbc`. It writes Forms 17 to 19 from SpellShapeshiftForm.dbc, the
   spells' Form Sets, the three stances as `A_SHAPESHIFT`, Tactical Mastery as
   `A_FORM_POWER_RETAINED`, `CAST_FLAG_NO_AURA_CANCEL` on spells the client shows no aura icon
   for, and `CAST_FLAG_LOCKS_FORM` on Nefarian's Berserk.
4. Call `debug_repair_after_publish` again. Each online warrior with no stance Aura gets the stance
   its client form byte shows, or Battle Stance, with that stance's passives. A druid form byte is
   left alone.

Offline warriors enter the world in Battle Stance unless they hold a stance Aura.

### Druid form migration

Bear, Dire Bear and Cat Form are now Forms 5, 8 and 1. `game_form` gains four END-appended columns
with defaults: `natural_attack_ms`, `attack_power_from_agility`, `clears_snares` and
`entry_chance_spell`. A Package Delta written before this revision omits them, so its Forms keep the
weapon combat profile, clear no snares and cast nothing on entry. The new Effect Kind
`A_FORM_ENTRY_CHANCE` (`0xD7`) carries Furor. `WorldEntity.stance` stays a column, but nothing reads
it, and the Module ignores the reserved `E_SET_STANCE`.

Until you reimport `spell` with `--dbc`, the druid form spells keep their old `E_SET_STANCE` rows,
so casting them enters nothing: no druid can enter a feral form, and a druid shown in one fights
with its weapon. The cast still spends its mana and starts the global cooldown. Before play resumes:

1. Publish the Module through a planned additive update.
2. Reimport `spell` with `--dbc`. It writes Forms 1, 5 and 8 with their combat profiles, snare
   clearing, Furor spells and passives (Cat 3025, Bear 1178 and 21178, Dire Bear 9635 and 21178),
   the three form spells as `A_SHAPESHIFT`, and Furor as `A_FORM_ENTRY_CHANCE` with the Form Set
   Cat, Bear and Dire Bear. Forms 17 to 19 get the new columns at their defaults.
3. Call `debug_repair_after_publish`. Each online druid whose client form byte shows 1, 5 or 8 and
   who holds no shapeshift Aura gets that Form's Aura and passives. Its mana goes into the Reserve
   Pool and the Form's pool starts empty. A dead or ghost druid gets no Form. The same repair's
   `repair_cast_auras` rewrites every held Furor Aura, online or not, from its old kind to
   `A_FORM_ENTRY_CHANCE`.

Druid talent passives whose Form Set names the feral Forms, such as Sharpened Claws and Feral
Instinct, now come and go with those Forms. Before, they held in every form. Players see the stat
change on the character sheet when they leave a feral Form.

A druid whose Auras change between the reimport and the repair is projected first and drops to
caster form, as does a druid in a form after a crash. Offline druids enter the world in caster form,
as they did before: an `E_SET_STANCE` form never survived logout.

### Remaining form migration

Travel Form, Aquatic Form, Ghost Wolf, Shadowform, Stealth and Moonkin Form are now Forms 3, 4, 16,
28, 30 and 31. `game_form` gains the END-appended column `blocks_mounting` with default false, and
`power_type` 255 (`lyracore_shared::form::OWN_POOL`) shows the unit's own pool. A Package Delta
written before this revision omits the column, so its Forms block mounting and taxis only when they
act as shapeshifted, as before.

From the publish on, breaking stealth ends every Aura of the stealth spell, not only its
`A_STEALTH` Aura. Until you reimport `spell` with `--dbc`, the six form spells keep their old effect
rows: no unit enters these Forms, Travel Form gives no speed, and Ambush, Garrote, Cheap Shot, Sap,
Pick Pocket and Premeditation stay refused, as they have been since Forms 17 to 19, because their
Form Set requires Form 30. Before play resumes:

1. Publish the Module through a planned additive update.
2. Reimport `spell` with `--dbc`. It writes Forms 3, 4, 16, 28, 30 and 31 with their passives
   (Travel 5419, Aquatic 5421, Moonkin 24905), the shapeshift effect of every spell naming those
   Forms as `A_SHAPESHIFT` (every Stealth rank, and creature spells such as Arantir's Deception and
   Spirit Shade Visual), and `blocks_mounting` on Forms 1, 3, 4, 5, 8, 16 and 31.
3. Call `debug_repair_after_publish`. First it ends Stealth remnants, online or offline: the Auras
   of a stealth spell whose unit no longer holds that spell's `A_STEALTH` Aura. An older break, on
   logout, a cast or a swing, shed only the `A_STEALTH` Aura, so such a rogue still carries
   Stealth's slow. Without this step the reimported shapeshift row would put that rogue in Form 30
   without stealth. Then `repair_cast_auras` rewrites the shapeshift row of every held Aura of
   these spells, online or not, to `A_SHAPESHIFT`. Each online Character is then projected: a
   stealthed rogue shows form byte 30 and keeps its energy, and a druid in Travel Form gets 5419. A
   druid who held one of these Auras beside a feral Form keeps the newer one. Creatures are not
   projected: a creature already holding Stealth 1785 (Defias Blackguard, Shadowy Assassin, Shadow
   Panther) keeps form byte 0 until it stealths again or respawns. Only its look is affected.

Offline units holding one of these Auras enter the world in its Form. Players see these changes:
Holy spells are refused in Shadowform and healing spells in Moonkin Form, as their Form Sets say;
Travel, Aquatic and Moonkin Form and Ghost Wolf refuse mounts and taxis; the Stealth openers work.

### Reputation flag migration

`game_faction` gains `reputation_flags_1` to `reputation_flags_4`, Faction.dbc `ReputationFlags`,
END-appended with default 0. A Character's default flags come from the same race and class slot as
its base standing. Until a reimport every default is 0: the login faction list marks no faction
visible, hidden or peace forced unless the Character has a row for it, and any faction can be set at
war. Reimport the `dbc` family straight after the publish. Shared import SQL defaults fill older
inserts.

`game_player_reputation` keeps its layout, so Transfer is unchanged and no repair runs. Login sends
a stored row as visible unless its faction is hidden or invisible forced, and at war when its row
says so. A faction at Hostile or Hated, stored or not, is at war, as vmangos `LoadFromDB` does,
unless it is peace forced and the earned standing is above Hated. A row written before the publish
of a faction that defaults to at war, at a rank above Hostile, reads as not at war.

From the publish on, war alone no longer makes an NPC refuse service. Vendors, trainers, taxis,
quest givers, bankers and auctioneers of a reputation faction refuse at Unfriendly or below, and
otherwise serve the Character, at war or not, as vmangos `CanInteractWithNPC` does. A quest giver
hides its mark only at Hostile or below.

### Resistance aura layer migration

Reimport `spell`, then call `debug_repair_after_publish` before play resumes. `A_MOD_RESISTANCE`
effects gain a layer in `p1`: 0 for flat resistance as before, 1 for source aura 83, 2 for
source aura 142 and 3 for source aura 101. Until the reimport every layer is 0: Bear, Dire Bear and
Moonkin Form, Thick Hide, Toughness and Lay on Hands add flat armor instead of multiplying the armor
from items, and Inspiration, Recklessness and Resurrection Sickness add or remove a flat amount
instead of a percent.
Repair copies the layer to stored Auras. No table schema changes.

### Exclusive resistance aura migration

Reimport `spell`, then call `debug_repair_after_publish` before play resumes. Source aura 143
(`SPELL_AURA_MOD_RESISTANCE_EXCLUSIVE`) now imports as `A_MOD_RESISTANCE` layer 4, where it was
`A_INERT`, and aura 182 imports as layer 5, where it was layer 0. Until the reimport, Mark of the
Wild, Gift of the Wild, Shadow, Fire, Frost and Nature Resistance, the Paladin Resistance Auras,
Aspect of the Wild and Prayer of Shadow Protection give no resistance, and Arcane Resilience adds
its amount as flat armor instead of that percent of Intellect. An `A_INERT` effect already stored
an Aura row, so a held exclusive buff has a `game_aura` row for its aura 143 effect. Repair copies
the kind, school mask and layer from the effect to every stored Aura, so it corrects the held
exclusive buffs and Arcane Resilience alike. No table schema changes.

### Global cooldown migration

`game_spell.gcd_ms` now comes from the source `startRecoveryTime`. An older import set 1500 for
every spell without the passive (0x40) or on-next-swing (0x4) attribute bit. Until you reimport
`spell` with `--dbc`, the old values stay:
- Battle, Defensive and Berserker Stance, and every other spell vmangos gives no global cooldown,
  start one for 1.5 seconds.
- Spells vmangos gives 1 second, such as the rogue Combo Point builders, keep 1.5 seconds.
- The few spells vmangos gives one but the old rule did not, such as Levitate, Water Breathing and
  Detect Traps, start none.

The change is in the importer only, so no Module publish, schema change or repair is needed. Reimport
`spell` from this revision before play resumes.

### Global cooldown category migration

A caster now has one global cooldown per `game_spell.gcd_category`, the source
`startRecoveryCategory`. The column is END-appended with default 0, and the public
`game_global_cooldown` table replaces `game_spell_cooldown`. The old table moves to `retired.rs`;
its rows end within seconds and nothing reads them. The new table starts empty, and no repair is
needed. Publish through a planned update; development reload requires an unchanged schema.

Until you reimport `spell` with `--dbc`, every existing spell is in category 0, so they all share
one global cooldown as before. Stances, Heroic Strike and the other spells without one are still
refused while a global cooldown runs. Reimport `spell` from this revision before play resumes.

A Package Delta written before this revision has no `gcd_category`, so its new spells are in
category 0: their global cooldown neither blocks nor waits for a category 133 spell. Emit the
Package again from a Base Snapshot of this revision, or set `gcd_category`, before you apply it.

### Interrupt flags migration

`game_spell.interrupt_flags`, `channel_interrupt_flags` and `prevention_type` hold the source
`InterruptFlags`, `ChannelInterruptFlags` and `PreventionType`. They are END-appended with defaults
2, 4 and 1, and the private `game_channel_delay` table starts empty, so no repair is needed. Publish
through a planned update; development reload requires an unchanged schema.

Until you reimport `spell`, every existing spell keeps the interrupt behaviour from before the
columns: damage pushes back a cast and leaves a channel running, and an interrupt effect stops every
cast and channel. Damage delays or cancels a channel, and Kick or Counterspell spares a spell vmangos
does not interrupt, only after the reimport. Reimport `spell` from this revision before play
resumes.

Two changes apply at publish, without the reimport. A creature's cast is no longer pushed back. A
ground-area tick and a hit from a spell with SPELL_ATTR_EX3_TREAT_AS_PERIODIC no longer push back a
cast, and the `on_damage_taken` hook reports them with `periodic` set to true.

A Package Delta written before this revision has no interrupt fields, so its new spells take the
defaults. Emit the Package again from a Base Snapshot of this revision, or set the fields, before
you apply it.

### Damage reaction migration

`game_pending_cast` gains the END-appended `cast_time_ms` (default 0), the full cast time that caps a
pushback. A cast in flight at the publish keeps 0, which caps nothing, so a hit can push it back past
its full cast time before it completes. No repair is needed.

Reimport `spell` from this revision straight after the publish, then call
`debug_repair_after_publish`. The reimport makes an `A_FLAG` effect keep its source aura id in `p1`,
and the repair writes that `p1` into each live Aura of the effect. After both steps, live
Concentration Aura, Barkskin and the other `SPELL_AURA_RESIST_PUSHBACK` Auras give their chance to
resist a pushback; until then they give none.

Four changes apply at publish. A cast pushback follows the vmangos steps instead of 500 ms twice. A
hit absorbed whole breaks the Auras that damage breaks and cancels a Hearthstone or mount cast.
Falling, drowning and fatigue damage break those Auras, cancel or push back a cast and end a Duel at
1 health; a Character immune to physical damage takes none of it. The `on_damage_taken` hook now also fires for a hit absorbed whole, for the hit that ends
a Duel, and for environmental damage, which reports attacker 0.

### Area target cap migration

`game_spell.max_affected_targets` holds the source `MaxAffectedTargets`. It is END-appended with
default 0, which means no cap, so no repair is needed. Publish through a planned update; development
reload requires an unchanged schema.

These changes apply at publish, without the reimport. No area spell stops at 20 units: an instant
area effect and a ground area tick reach every unit they select. An instant or chain area spell that
harms picks units by the ground area's rule: it hits a neutral creature without reputation, spares
a reputation faction the Character is not at war with, and an unflagged Character's area spares
another Character outside a Duel. Every harmful area spell, instant or a ground area tick, now
passes over a totem and a unit whose flags make it not attackable or not selectable. A friendly area
(`T_AREA_ALLY`) helps only units friendly to its caster, no longer neutral ones. Target 30 and
helpful targets 7 and 8 import as `T_AREA_NOT_HOSTILE` (11), which keeps helping every unit not
hostile to the caster; until the reimport those spells keep `T_AREA_ALLY` and help only friendly
units.

The importer now writes vmangos party targets 20, 33 and 34 as `T_PARTY_AREA` (9) and raid target
56 as `T_RAID_AREA` (10), which reach only the caster's Group. Until you reimport `spell`, these
spells keep `T_AREA_ALLY` and help every friendly unit in their radius, and a spell that vmangos
limits with MaxAffectedTargets hits every unit in its area. Reimport `spell` from this revision
before play resumes. An Operator Content edit now accepts effect targets up to 11.

A Package Delta written before this revision has no `max_affected_targets`, so its new spells have no
cap. Emit the Package again from a Base Snapshot of this revision, or set the field, before you
apply it.

### Area target from the selected unit migration

No schema changes. The importer now writes vmangos target 37 as `T_TARGET_SUBGROUP` (12), target 45
as `T_CHAIN_ALLY` (13) and target 61 as `T_TARGET_GROUP_CLASS` (14). Until you reimport `spell`,
Prayer of Fortitude, Gift of the Wild, Arcane Brilliance, the Greater Blessings, Chain Heal and
Healing Wave keep `T_TARGET_ALLY` and reach only the selected unit. Reimport `spell` from this
revision before play resumes. An Operator Content edit now accepts effect targets up to 14. A
Package Delta emitted from an older Base Snapshot writes these effects with target 2; emit it again
from a Base Snapshot of this revision.

### Melee reach migration

The new `game_display_combat_reach` table starts empty after a publish, so every unit keeps the
default 1.5 yd combat reach and a 5 yd Melee Reach. Reimport the `creatures` family with `--dbc`
before play resumes; large creatures and Tauren then reach as far as vmangos allows. Without
client data the import stores a display scale of 1, as it does for template scales.

### Reserve Pool migration

`game_world_entity` gains three END-appended columns: `reserve_power_type` (default 255),
`reserve_power` and `reserve_max_power` (default 0). The default 255 is the "no Reserve Pool"
value, not a power type, so every existing row holds none, which is true: before this change no
Form showed a pool other than the unit's own. No repair or reimport is needed, and the Transfer
codec and Native Host layouts are unchanged. A Package Form that shows a pool other than a unit's
own, such as rage for a druid, reserves that unit's own pool on its next entry or world entry.
A Package Form whose `power_type` is not a power type (above 4) is now refused at apply; an
already applied one keeps the unit's pool and logs a warning on entry.

### Aura charge migration

Every Aura now freezes its spell's proc profile and `proc_charges`, not only `A_PROC_TRIGGER` and
`A_PROC_DAMAGE` rows, and adds the caster's `SPELLMOD_CHARGES` modifiers. No schema change and no
reimport are needed: the `spell` family already imports `proc_flags`, `proc_chance` and
`proc_charges` for every spell, and `spellmeta` already imports every `spell_proc_event` row; the
Module now gives a first rank's row to its higher ranks.

An Aura applied before this publish carries no profile, so it shows no charge count and spends
none. `debug_repair_after_publish` re-freezes each Aura that has neither proc flags nor charges
with its spell's full charges. Without the repair, such an Aura stays uncharged until it is
reapplied. The repair refills a live mixed holder once: Holy Shield's block row gets 4 charges,
and the holder spends from the larger count of its rows, so a Holy Shield with charges already
spent goes back to full.

### Creature mechanic immunity migration

`game_creature_template` gains the END-appended column `mechanic_immune_mask` with default 0, which
means no template immunity, so every existing template is unchanged until a reimport. Reimport the
`creatures` family to fill it from the World Source; then bosses and elites refuse the mechanics
their vmangos template names. A live creature reads its template's mask on each check and keeps no
copy, so it needs no repair, respawn or `debug_repair_after_publish` step.
Package Deltas may claim the column; one that omits it keeps the default. The Operator Content API
does not carry it, so an Operator update keeps the template's mask.

### Follow-up Cast migration

`game_spell_follow_up` is a new table and starts empty, so no spell makes a Follow-up Cast after the
publish. Reimport the `spell` family to fill it; then Divine Shield, Divine Protection and Blessing
of Protection apply Forbearance and a second bubble on that unit is refused. Forbearance (25771) is
already imported. No existing row changes, so the publish needs no repair, and a unit that is
already shielded gets no Forbearance until its next bubble.

### Follow-up claim migration

No table changes; `game_spell_follow_up` exists since the Follow-up Cast migration. Reimport the
`spell` family straight after the publish. Until then:

- Power Word: Shield applies no Weakened Soul. The Module no longer reads the old `A_ABSORB` `p1`
  link, and the follow-up rows that replace it come with the import. So rank 1, which the link
  covered, can be recast on any unit that has no live Weakened Soul.
- Bandages still apply Recently Bandaged through the old synthetic trigger effect, and Recently
  Bandaged still refuses the next bandage by its immunity. The item check that refused a bandage
  by aura id is gone.

The reimport drops the synthetic bandage trigger and the `p1` link, and writes follow-up rows for
the 19 First Aid spells and all 11 Power Word: Shield ranks; before, only rank 1 linked Weakened
Soul. Live Recently Bandaged and Weakened Soul Auras need no repair: the imported spells were
already aura 77 immunities with bit 0x100. A Shard without a spell import keeps the bandage rows
its `init` seeded, whose Recently Bandaged no longer refuses a bandage; recreate it to get the new
seed. `debug_repair_after_publish` updates the shield fixture and Weakened Soul seeds.

### Form model migration

`game_form` gains the END-appended columns `alliance_display_id` and `horde_display_id` (default 0)
and `display_scale` (default 1). A Form with model 0 for a unit's team keeps the unit's own model.
A Package Delta written before this revision omits them, so its Forms show no model, as before.

Until you reimport `spell` with `--dbc`, every imported Form keeps model 0, so no unit changes model.
Before play resumes:

1. Publish the Module through a planned additive update.
2. Reimport `spell` with `--dbc`. It writes the models and scales of Cat (892 or 8571, 0.8), Bear and
   Dire Bear (2281 or 2289, 1), Travel (632, 0.8), Aquatic (2428, 0.8), Moonkin (15374 or 15375, 1)
   and Ghost Wolf (4613, 0.8). Stances, Shadowform and Stealth stay at model 0.
3. Call `debug_repair_after_publish`. It projects each online Character, so a druid already in a
   Form takes the Form's model and scale. Offline Characters take it on world entry. Creatures are
   not projected.

From the publish on, `form::project_form` recomputes the unit's model: a transform Aura wins over
the Form's model, the Form's model wins over the unit's own, and a Character on the Horde side
takes the Horde model while a creature takes the Alliance one. Players see a Form's model and scale
change for every viewer, with one VALUES update for the display id and one for the scale.

### Form passive condition migration

`game_form_spell` gains the END-appended columns `required_spell` and `amount_spell` (default 0), so
every existing passive keeps no condition. A Package Delta written before this revision omits them,
and its passives keep no condition, as before.

Until you reimport `spell` with `--dbc`, the feral Forms have no Leader of the Pack or Heart of the
Wild rows, so druids get neither, as before. Before play resumes:

1. Publish the Module through a planned additive update.
2. Reimport `spell` with `--dbc`. It writes Leader of the Pack 24932 with `required_spell` 17007 on
   Forms 1, 5 and 8, and Heart of the Wild 24900 on Form 1 and 24899 on Forms 5 and 8 with
   `amount_spell` 17003.
3. Call `debug_repair_after_publish`. It projects each online Character, so a druid already in a
   feral Form gets the passives its talents give. Offline Characters get them on world entry.

Players see a druid with Leader of the Pack give its Subgroup in range 3 percent crit in Cat, Bear
and Dire Bear Form, and Heart of the Wild raise a druid's Strength in Cat Form and Stamina in the
bear Forms by its rank's percent.

### Cast item migration

`game_pending_cast` gains the END-appended `cast_item_guid` (default 0), and an Item cast now uses
up its Item when the cast goes off, not when it starts. Zero means no cast item. A timed Item cast
in flight at the publish already used up its Item at start, so zero is right for it: it completes
without using up another, and its cooldown category still marks it as an Item cast. No repair or reimport is needed, and the Native Host layouts are unchanged.

### Taxi team mount migration

`game_taxi_node` gains `own_mount_horde` and `own_mount_alliance`, end-appended with default true.
Reimport the `dbc` family straight after the publish. Until then every node passes the node-status
query's team filter for both teams, including a node with no mount at all, which the old resolved
display check skipped; so a nearer mountless node can be reported as not known. The reimport writes
both flags from each team's own mount entry. No repair is needed.

### Taxi network migration

`game_taxi_node` gains `in_taxi_network`, end-appended with default true. Reimport the `dbc` family
straight after the publish. Until then every node counts as in the taxi network, so a flight
master's lookup can land on a node that only spell paths leave. The taxi menu, the learn step and
the node-status query now share one lookup with no 10-yard limit. A Character who opened a menu
before the change may have learned a node that lookup now skips; no repair is needed, and the
node stays known. The reimport writes the flag from `spell_template` effect 123 and `TaxiPath`.

### Taxi route clock migration

`game_taxi_flight_schedule` keeps its columns. Each firing now rewrites its row with a new interval,
the wait to the next due tick, so the 100 ms interval of a flight in the air at the publish changes
at its next firing. No repair is needed.

The row stays an interval because SpacetimeDB 2.14 deletes a fired one-shot row even when the
reducer traps, which would leave the flyer hanging in the air until it logs in again. A trapped
firing rolls back its rewrite, so the interval row keeps its old wait and fires again after it. A
rewritten row has a new hash, so the scheduler queues only the new wait. A firing rewrites the row
as its last write: the scheduler takes a rewrite's queue entry before the transaction commits, and a
trap after the rewrite can leave that stale entry in place of the retry.

A rollback to an older Module keeps each flight's last interval, at most a second. The older route
clock then advances and lands the flight on that interval, up to a second late.

### Trainer skill requirement migration

`game_trainer_spell` gains `required_skill` and `required_skill_value`, end-appended with default 0.
Reimport the `trainers` family straight after the publish. Until then no offer carries a skill
requirement, so a Character can buy any rank or recipe that its level allows. The primary
profession limit applies at once: it counts the Character's own `game_player_skill` rows, so a
Character who already holds more than two primary professions keeps them and cannot learn another
first rank. No repair is needed.

### Quest and gossip script migration

The private `game_quest_script` and `game_gossip_script` tables are new and start empty; the
importer loads them through `load_rows`. `game_creature_ai_summon_expiry` gains `despawn`,
end-appended with default `TimedOrCorpse`, the rule every summon had, so a summon alive across the
publish keeps its lifetime. The stored `RelayInstruction` gains `Move`, `Summon` and `TurnToTarget`
after its existing variants, so stored Relay Definitions keep their discriminants. SpacetimeDB
classifies the appended variants as a client-breaking change: the plan disconnects every client
and ends every World Session, as [Removing a table](#removing-a-table) describes. Publish as a
planned update with gameplay closed. The publish deletes no data. No reducer argument or Package
band changes, and no Package builds or reads either new table.

**The publish alone starts no script.** With no rows no quest or gossip script starts and every
quest with the shareable flag can still be shared. From the publish on a Relay Definition's
`nearby-creature` and `nearby-gameobject` subjects resolve the nearest match, where they took the
lowest guid, and `despawn-source` takes a delay; no definition the vmangos import wrote before
used either.

Reimport with one command: `--family creature-ai` with the updated importer, and `--packages` as
for a `quests` or `gossip` import. It writes the `quests` and `gossip` families in the same run and
replays their Package Deltas, so the Relay Definitions, the quest event requirements and the rows
that start the scripts arrive together. The combined import of `import-world.sh` writes them too.
The run is not one transaction: if it fails part-way, rerun it, and a rerun writes the same rows.
A `quests` or `gossip` import alone writes no event requirement; a row it writes for a script the
catalogue lacks starts nothing. A Character already on a quest that gains an event requirement
gets its credit when the script next runs for them. A split Realm reimports on each Shard; a Relay
Run lives on the Shard of its source creature. See
[script tables](data-ingestion.md#script-tables).

### Quest availability migration

The private `game_quest_availability` and `game_quest_prerequisite` tables are new. Reimport the
`quests` family straight after the publish. Until then no quest has an exclusive group, a maximum
level or a predecessor beyond its `prev_quest_id`, so each of those quests is offered and accepted
as before. The reimport also clears a `prev_quest_id` that names a breadcrumb or a missing quest,
as vmangos does. A Character already on two quests of one exclusive group keeps both; no repair is
needed.

The next-quest-in-chain check needs no reimport: it reads `next_quest_id`, which existing quests
already hold. From the publish on, a Character who has taken or finished a quest's next quest in
its chain can no longer take that quest, and its giver no longer marks it.

### Quest chain index migration

`game_quest_template` gains a `by_next_quest` index on `next_quest_id`. SpacetimeDB builds it in the
publish; no reimport or repair is needed. From the publish on, a Character on a quest, not failed
or rewarded, whose `next_quest_id` names another quest can no longer take that other quest, and its
giver no longer marks it. A giver also shows the blue repeat mark over a repeatable quest the
Character was rewarded for, unless the quest has flag 0x100.

### Quest deadline index migration

`game_character_quest` gains a `by_active_deadline` index on `rewarded`, `failed` and
`deadline_micros`. SpacetimeDB builds it in the publish from the rows already stored; no backfill or
repair is needed. The quest timer pass reads only active rows whose deadline has passed, so a timed
quest fails at the same tick as before.

### Quest item bonding migration

An item whose template has quest bonding (`bonding` 4, `BIND_QUEST_ITEM`) is now soulbound from the
moment a grant stores it, as `Player::StoreItem` does. Bonding 5 binds nothing. No schema change
and no reimport is needed. An item stored before this publish keeps `soulbound = false`, so its
owner can still trade, mail and auction it, and its recipient's copy then binds. A later grant that
merges into its stack binds it. To bind the rest, list the entries with
`SELECT entry FROM game_item_template WHERE bonding = 4` and run
`UPDATE game_item_instance SET soulbound = true WHERE entry = <entry>` for each. Run it only when
the Operator wants those items bound at once; the Module needs no repair to work. The SQL bypasses
the World Session observer, so an online client can show a stale soulbound tooltip until an
inventory change or a relog.

### Quest requirement migration

`game_quest_template` gains `required_skill`, `required_skill_value`, `required_min_rep_faction`,
`required_min_rep_value`, `required_max_rep_faction` and `required_max_rep_value`, end-appended
with default 0. Reimport the `quests` family straight after the publish. Until then no quest has a
skill or reputation requirement, so each such quest is offered and accepted as before. A Character
who already holds a quest it no longer meets keeps it; no repair is needed. Package Deltas written
before the change omit the columns and still apply, with no requirement.

### Quest retake migration

The private `game_character_quest_retake` table is new and starts empty. It needs no backfill: a
rewarded quest row already holds its reward record. A Character who retook a repeatable quest
before the publish lost that record, so its follow-up stays closed until the next turn-in, as
before. From the publish on, a retake keeps the record, and abandoning the retake returns the row
to rewarded.

`game_character_quest_retake` is a Character-owned Transfer table. A blob from an older source lacks
it and imports with no rows. An older destination refuses the new manifest, so update both Shards
before moving active World Sessions.

### Quest share migration

The private `game_quest_share` table is new and starts empty, so no Quest Share survives the
publish. A Character takes a quest from a Group member only through that member's Quest Share, and
a push needs the source shareable bit in `game_quest_flags`. #977 added that table on 2026-11-04,
and the world importer fills it. Sharing works only on a Realm whose quests were imported on
or after that date; a quest with no flags row, such as an authored quest, is not shareable. A
Package quest is shareable when its Package Delta claims a `game_quest_flags` row with the shareable
bit. The claim adds a table to the quest Package Delta family and changes no row layout; a Package
Delta written before it applies unchanged, and its quests stay unshareable. The importer clears and
refills `game_quest_flags` with the quest import, and the Package replay that follows writes the
claims back, so a quests reimport restores the base flags of a quest whose Package claim was
removed.

### Quest reward migration

`game_quest_template` gains `required_money` and `rew_rep_faction_3`, `rew_rep_value_3` through
`rew_rep_faction_5`, `rew_rep_value_5`, end-appended with default 0. Reimport the `quests` family
straight after the publish. Until then no quest has a money cost or a third to fifth reputation
reward, so each such quest turns in as before. A turn-in now grants `reward_xp` scaled by the
Character's level above the quest, so a quest whose `reward_xp` is 0 grants none, where it used to
grant a level-based amount. At level 60 it pays `reward_money_max_level` and no XP, where it used to
pay six copper per XP. A Package Delta that relied on the XP fallback must set `reward_xp`. A quest
with `required_money` is incomplete until the Character holds the money. A quest that sets both
`reward_money` and `required_money` needs the cost first, then pays the cost and the reward. Package
Deltas written before the change omit the new columns and still apply.

### Quest reward spell migration

`game_quest_template` gains `reward_spell` and `reward_spell_cast`, end-appended with default 0, and
`game_quest_reward_spell` moves to `retired.rs`. Spell effect 36 now imports as `E_LEARN_SPELL`
(code 0x2D); older spell rows keep it as `E_SCRIPTED`, which trainers still read as a learn effect.
Reimport the `spell` and `quests` families straight after the publish. Until then no quest shows or
casts a reward spell, so a quest that taught a spell teaches nothing. After the `spell` reimport, a
recipe, tome or manual teaches its spell when it is used. Item use checks the item's class, race,
required skill and required reputation from the publish on. No repair is needed. Package Deltas
written before the change omit the columns and still apply, with no reward spell.

### Repair cost migration

`game_durability_cost` and `game_durability_quality` are new, private tables from
`DurabilityCosts.dbc` and `DurabilityQuality.dbc`. They need no data migration. Reimport the `dbc`
family straight after the publish. Until then both tables are empty, so a repair request repairs
nothing and a damaged item cannot be sold. vmangos skips an item with no cost row, and so does the
Module.

### Taxi multi-hop migration

`game_active_taxi_flight` gains `current_leg_index`, end-appended with default 0. The private
`game_taxi_flight_leg` table is new. A flight already in the air has no leg rows, so it is a
one-leg route on leg 0 and flies as before. No repair is needed.

### PvP Flag migration

`game_pvp_flag_timer` is a new private one-shot schedule, and `CastRefusalReason` gains the
append-only codes 30 and 31. No repair or reimport is needed. A Character online at the publish
carries no PvP Flag until it toggles PvP, moves in a PvP-enforced zone or joins PvP combat. From
then on another Character can harm it only while the flag is set or in a started Duel.

### Spell threat migration

The private `game_spell_threat` table is new and starts empty. Until you reimport the `spellmeta`
family, no spell adds flat table threat and every multiplier is 1, so Sunder Armor adds no threat
and Heroic Strike only its damage. Harmful Auras no longer add `level * 5` threat either way, and a
Paladin's direct heal now draws a quarter threat a point. No repair is needed.

### Native Relay events

Combat, spell cast, spell impact, Speech and emote notifications use SpacetimeDB event tables. Each
adds `_live` to its original table name, such as `game_combat_event_live`. The original
`game_combat_event`, `game_spell_cast_event`, `game_spell_impact_event`, `game_chat_event` and
`game_emote_event` stay ordinary tables with their published schemas, and share each row type with
the event table. The Module writes new notifications only to the event table, nothing reads the
original tables, and the repair after publish empties them.

SpacetimeDB refuses a change to an existing table's event flag. Keep the old declarations and
their indexes for additive schema compatibility. Do not clear a Shard to make this migration apply.

Event tables reach connected subscribers without initial replay, cached rows, update callbacks or
delete callbacks. The Module emits client packets in the transaction that changes gameplay state. A
reconnect restores durable state and receives later notifications. Events emitted during a Transport
Loss are not replayed. Event inserts still enter the commit log, so they do not replace history
retention. See the [event table contract](https://spacetimedb.com/docs/tables/event-tables/).

`game_group_event` and `game_system_message_event` keep their published storage. Group
notifications go directly from the Module; login also reads pending system messages.

Durable tests observe notifications through subscriptions opened before the action. A SQL read
after the action sees an empty event table.

### Loot stack range migration

`game_creature_loot`, `game_pickpocket_loot`, `game_gameobject_loot`, `game_skinning_loot` and
`game_fishing_loot` gain `min_count`, end-appended with default 0. Zero keeps a row's stack fixed
at `count`, so rows written before the change drop as before. Reimport the `items` and `loot`
families after the publish; until then every drop still gives its largest stack. The Operator
Content API loot rows and the Package Delta loot tables carry `min_count` too; a Package Delta
that omits it inserts zero.

### World Session end migration

A split Realm adds the `idc_end_world_session` reducer, the `game_world_session_end` outbox and the
`game_world_session_end_retry` schedule. Both tables start empty. Publish the World Shards before
the Realm Shard. A World Shard on the old Module refuses the new call. A newer connection for an
Account with a World Session on that Shard then waits the full 90-second bound before the Realm
Shard admits it, and the older World Session continues until its next request fails or it closes.
A Realm Shard on the old Module never sends the call, so the World Shards may go first.

The owed end adds the private scheduled `game_world_session_owed_end` table to the Realm Shard. It
starts empty; no reducer argument changes. A Realm Shard on this Module sends an owed end to a World
Shard on an older Module again every 30 seconds until that World Shard is published or the World
Session closes, so publish the World Shards first here too. A `game_world_session_end_retry` row
that the previous Module scheduled at a resend time waits on to its deadline, and the waiting ticket
owes the end again on its next Login Queue pass.

Arrival stamps (#1286) END-append `arrival` to `game_native_away` and `arrival` and `sent` to
`game_world_session_owed_end`, all defaulting to 0, and add the private `game_native_handed_off`
table, which starts empty. No reducer argument changes, so the idc bindings stay as they are. Rows
from before the publish carry arrival 0 and match each other. An owed end from the previous Module
has `sent` 0, so no answer counts for it, and it goes out once more 30 seconds later.

Either publish order is safe. Publish the World Shards first, as for the rest of this section. Until
the second publish, each order leaves one hazard:

- World Shards first: the Realm Shard on the previous Module still ends an owed end on any Ok answer
  from its World Shard, late or not. A World Shard on this Module no longer reports a connection it
  holds nothing of, so a stale away record that names it makes a waiting ticket wait the full
  90-second bound.
- Realm Shard first: World Shards on the previous Module still report a connection they hold
  nothing of, and still report one they handed on by Transfer when the Native Host detaches it. A
  late report can end the owed end and the away record of a World Session that came back to that
  World Shard until it is published.

### World Session proof migration

`game_native_world_connection` gains `proven`, end-appended with default `None`. SpacetimeDB 2.14
disconnects every client when a publish adds a column, and each World Session is its own client
connection, so `on_disconnect` closes every World Session and deletes its connection and cipher rows.
No World Session survives the publish holding `None`. Make this release a planned update with
gameplay closed; players log in again afterwards and authenticate under the new Gate. No reducer
argument and no Host layout changes, so the Host and the Module may be published in either order. No
repair is needed.

### Away revocation check migration

The Realm Shard gains the private scheduled `game_away_revocation_check` table and its
`check_away_revocations` reducer. Adding a table disconnects no client, so away World Sessions
survive the publish without a running check. Call `debug_repair_after_publish` on the Realm Shard,
which starts the check while a World Session is away; the next world entry starts it too. The check
ends an away World Session through `idc_end_world_session`, which World Shards already answer, so
the publish order does not matter.

### Movement height check migration

`game_config` gains `movement_height_checks_enabled`, end-appended with default false. The Flight
and Under-world movement violations stay off until an Operator turns the Gate on after a live
measurement ([vmap rollout](operations/vmap-rollout.md#movement-height-checks)). No repair is
needed.

### Superseded vmap generations

Before this change, activating a vmap generation marked the map's previous one discarded and kept
all its rows, and `discard_vmap_generation` returned early for a discarded generation. A Shard that
re-imported a map N times holds N superseded generations in full. Publishing this Module removes
none of them and changes no table. `discard_vmap_generation` now clears a discarded generation in
calls of about 4 MB each, and the next `--apply` import clears the maps it imports. Publish the
Module before that import: the importer calls `remove_discarded_vmap_generation`, which an older
Module lacks ([superseded generations](operations/vmap-rollout.md#superseded-generations)). The
clear-first `import_vmap_chunks` and `import_vmap_chunks_append` reducers are gone; nothing called
them.

### Unit row index migration

`game_world_entity` loses four secondary indexes: `by_map`, `by_grid`, `by_cell_entry` and
`by_regeneration_type`. Their readers use `by_cell`, whose `(map_id, instance_id)` prefix reads a
partition, and `by_regeneration_type` had none. The planner removes each index (`RemoveIndex`):
SpacetimeDB builds nothing, rewrites no row and disconnects no client. Publish through a planned
update; development reload requires an unchanged schema. Run `debug_repair_after_publish` as after
every publish; this change needs nothing more. The playerbots and dungeons Packages read `by_cell`
from the same release, so apply them with this Module.

## 2. Tooling gotchas

- **`spacetime sql` (2.5):** no `ORDER BY`, no `IN` or subqueries, no `Timestamp` or `Identity`
  literal. A range filter on a single column can wrongly return 0 rows; use a histogram or
  `COUNT`. To load a `Timestamp` column, go through a reducer that stamps `ctx.timestamp`.
- **`spacetime sql` INSERT fills columns by table position.** The values go to the table's columns
  in declaration order, whatever order the named list gives, and nothing reports the mismatch. Name
  columns in table order. The Native Host's `host.sql`, the importer and `Standalone::assert_sql`
  put a named INSERT in the published order; see §1 item 2.
- **`spacetime sql` prints whole floats without a decimal point.** A regex that reads a coordinate
  back needs `-?[0-9]+(\.[0-9]+)?`, or a Character parked at exactly `x=-8890.0` fails every
  "did it arrive" poll.
- **`spacetime call` u64 arguments:** shell-quote the decimal argument to keep it intact. Inside
  structured arguments, keep u64 fields as JSON numbers, for example
  `'{"guid":9007199254740993,"ownership":null}'`. JSON strings in those fields are refused. CLI
  2.7.1 forwards numeric argument text unchanged; avoid float-based intermediates when you build it.
  See the pinned [argument
  assembly](https://github.com/clockworklabs/SpacetimeDB/blob/v2.7.1/crates/cli/src/subcommands/call.rs#L111-L130)
  and [HTTP
  body](https://github.com/clockworklabs/SpacetimeDB/blob/v2.7.1/crates/cli/src/api.rs#L69-L76).
- **A bare `spacetime publish` drops the debug tables.** `lyracore publish` builds with
  `--features=debug_reducers`, passes `--yes`, runs preflight first and refuses `-c`. A bare
  `spacetime publish` omits the feature, so its plan drops the feature-gated tables. Accepting that
  plan drops the empty ones and aborts if one holds a row (see [Removing a table](#removing-a-table)).
- **`#[default(0)]` on a u64 breaks only at deploy.** It encodes four bytes where eight are
  expected ("data too short for u64: Expected 8, given 4"), and no unit test sees it. Write
  `#[default(0u64)]`. `./lyracore preflight` checks every `#[default(...)]` encoding offline, with
  the pinned SpacetimeDB version gate, schema extraction and RLS-filter validation. Run it before
  every publish.
- **`game_package_import` is private.** Read it with `spacetime sql` only, with an equality filter
  on `family`. `lyracore packages apply` is the supported way to change it; never write it by hand.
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
  uses the exact vmap ray (`vmap::los_ray`, WMO only) when `game_config.vmap_enabled` is on, and
  the rasterized nav obstacle grid when it is off. A spot that looks open can sit inside geometry,
  and then the fight stalls with an armed row, `last_swing_ms=0` and no error. Probe the ray that
  will gate it: `spacetime call lyracore -- debug_vmap_ray <map> <x0> <y0> <z0> <x1> <y1> <z1>` on
  a vmap-enabled map (require `los=None`), or `spacetime call lyracore -- debug_nav_leg <map> <x> <y> <x2> <y2>`
  on a grid-only one (require `has_los=true`). A stationary automated client only
  reaches the 5-yard standstill melee range, so put fight fixtures at 4 yards or less unless the
  client walks in. A level-1 Character in an imported world is a valid aggro target for nearby
  spawns, so disposable test Characters default to level 5.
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
opens no WoW listeners. A Native Host service needs the Native Host executable and those
variables; use this unit's restart, descriptor and log settings as its base. After you repair a
start-limit failure, run `systemctl reset-failed` on the unit before you start it again.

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

After you replace the binary, restart the unit and repeat those checks. Never delete
`/var/lib/lyracore/spacetimedb` during an upgrade: it is the node's database state. The unit binds
to loopback. Do not change its listen address to expose it.

### SpacetimeDB never deletes its own history

SpacetimeDB 2.7.1 keeps every commit-log segment, snapshot and daily module log until someone
deletes them. On a busy Shard this fills the disk: on 2026-09-28 the `lyracore` database held
73 GB of history, and the next deploy had no room to build. The Native Host's own cleanup runs only
during Development reload.

Never delete files under `replicas/` by hand. A restart needs the newest valid snapshot and every
segment after it, and a gap between segments stops the database from starting. Deleting a segment
in the middle, or the newest snapshot, makes the database unrecoverable. Install the pruner, the
disk monitor and the journald cap from the [disk policy](./operations/disk-policy.md) before
another sustained bot run.
