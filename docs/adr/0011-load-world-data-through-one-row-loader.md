# 0011. Describe each world-data row once and load it through one Row Loader

## Status

Accepted, 2026-11-30: the maintainer accepted decisions 1 to 6, 8 and 9 as written. Decision 7 and
its step 9 are not decided, and no other step depends on them. Every count and line below was
checked against `main` at `66def171d`. The review that prompted this ADR used `0bad76bbd`; none of
the files cited here changed between them. Each section ends with its decision, and
[Decisions](#decisions) lists them.

## Context

Static world data reaches a Shard through five kinds of writer: the base import, Package Delta
apply, the Operator Content API, seeds and test fixtures. Each one restates the columns of the
tables it writes. A new column on `game_item_template` can touch nine places today, the struct
included, and the base import's positional SQL is the reason [danger zones](../danger-zones.md) §1
item 2 exists.

The review's claims, checked against the code:

| Claim | Result |
| --- | --- |
| SQL `INSERT`s of at most 32 KiB or 500 rows (`importer/src/dump.rs` ~331) | Confirmed, `dump.rs:331` |
| One `spacetime sql` process per statement (`importer/src/shard.rs` ~65–88) | Confirmed, `shard.rs:65`; each call also runs `spacetime describe` once |
| Terrain, nav, vmap, spawns and EventAI go through packed-string reducers, one `spacetime call` per batch (`terrain.rs` ~157–181) | Confirmed. Vmap uses staged generations, not the clear-first reducers |
| `import-world.sh` ~15–18 builds and runs the debug importer | Confirmed, lines 15 and 18; ten lines of the script name `target/debug` |
| The first `import_terrain_chunks` batch deletes the whole table (`module/src/terrain.rs` ~237) | Confirmed, `terrain.rs:234`; `import_nav_chunks` does the same (`nav.rs:147`) |
| Package Delta: `datascripts/` → `lyracore-package-delta` → `module/src/package_import/*`, replayed after every base import | Confirmed |
| Operator content reducers with their own DTOs | Confirmed for items and creatures. Spell edits already take the full row types |
| Seeds as struct literals in `seed.rs`, run in `init` and `debug_repair_after_publish` | Confirmed (`seed.rs:106`, `operations.rs:30`). Most literals extend `T::blank()` |
| `Standalone::insert_row`, `host.sql` with `sql_defaults.py` | Confirmed. `insert_row` already takes defaults from the published Module definition |
| `game_item_template` has 80 fields, an 80-placeholder `format!` and an 80-name list (`world_import.rs` ~1202, ~1968) | Confirmed. The `format!` has 78 placeholders and two literal zeros |
| 372 `column(..)` lines in `schema.rs` | 371 |
| 370 field arms in `package_import` | Confirmed, 370 |
| DTO in `operator_content/items.rs` ~85 | Confirmed, `item_fields!` names all 80 columns (59 editable, 21 kept) |
| `import_sql_defaults.txt`, 122 lines | Confirmed. Every line repeats a `#[default]` already declared on the struct |
| `datascripts/lib/schema.ts` lists `game_item_template` | Wrong. It lists only `game_spell` and `game_spell_effect` |
| `module/build.rs` enumerates every `#[table]` for the `character_owned!` sweeps | Half right. It enumerates every `#[table]` for `table_catalog.rs`; the sweeps come from `character_owned!` markers |

## 1. Inventory

| Writer | Entry | Writes | Transport | Unit of work | Used by |
| --- | --- | --- | --- | --- | --- |
| Base import, SQL | `importer/src/dump.rs:331` `push_insert`, `shard.rs:65` | Templates, catalogues, loot, quests, gossip, DBC tables: 87 column lists | SQL text, one `spacetime sql` process per statement | ≤ 500 rows or ≤ 32 KiB; one transaction each; a failed run leaves a partial family | Operator import |
| Base import, spawns | `world_import.rs:1390`, `creatures/spawn.rs:559`, `gameobject.rs:1761` | `game_creature_spawn`, `game_gameobject` | `,`/`;` string, one `spacetime call` per batch | 250 spawns; the first batch clears and despawns | Operator import |
| Base import, EventAI | `importer/src/eventai.rs:6`, `eventai/loader.rs:37`, `relay.rs:377` | Definitions, relay catalogue | Packed string | 64 KiB per call; the relay catalogue in one call | Operator import |
| Base import, models | `importer/src/go_model.rs:206`, `module/src/go_model.rs:66` | `game_go_model` | Packed string | One call per batch | Operator import |
| Terrain | `importer/src/terrain.rs:157`, `module/src/terrain.rs:234` | `game_terrain_chunk`, deep water | Packed text heights | 24 cells, about 30 KB; the first call deletes both tables; every non-empty call bumps the navigation revision | Operator import |
| Navigation | `importer/src/nav.rs:19`, `module/src/nav.rs:147` | `game_nav_chunk` | Packed string | 28,000 bytes; the first call deletes the table | Operator import |
| Vmap | `importer/src/vmap.rs:1291`, `module/src/vmap.rs:228`–`406` | Vmap generations, chunks, coverage | Hex in packed strings | 28,000 bytes; stage, append, verify, activate; resumable | Operator import |
| Vmap, clear-first | `module/src/vmap.rs:700`, `:714` | `game_vmap_chunk` | Packed string | No importer caller; [the runbook](../operations/vmap-rollout.md) forbids it | Nobody |
| Import stamps | `module/src/import_meta.rs:42` | `game_import_meta` | Reducer arguments | One call per family | Operator import |
| Package Delta apply | `importer/src/package_delta.rs:81`, `module/src/package_import.rs:159` | Claimable tables of one Import Family | JSON artifacts in one `String` | A whole family in one transaction | Package apply, after every base import |
| Operator Content API | `operator_content.rs:115`–`182`, `operator_content/items.rs:150`, `creatures.rs:190`, `spells.rs:42` | Spawns, item and creature templates, vendor offers, loot, spells | SATS JSON over HTTP | ≤ 256 spawn edits, ≤ 64 template or spell edits, one transaction | World Editor |
| Seeds | `module/src/seed.rs:36`, `:106` | Fixtures and curated rows | Rust in a reducer | `init`, `debug_repair_after_publish` | Every Shard |
| Taxi fixture | `module/src/taxi.rs:17` | Reserved taxi rows | Reducer | One call | `import-world.sh` |
| Durable tests | `lyracore-test-support/src/lib.rs:346` `insert_row`, `:460` `assert_sql` | Any table | SQL over HTTP | 738 `insert_row(s)` calls in 146 files; 1,325 `assert_sql` calls | Tests |
| Native checks | `native-host/host.py:204` `sql` | Any table | SQL over HTTP through `sql_defaults.py` | One extra `SELECT * … LIMIT 1` per statement; 384 `sql(` calls | Native checks |

Hand-written statements of each column, for the five widest world-data tables. The struct is the
one statement that must stay; every other column is a restatement.

| Restatement | `game_item_template` (80) | `game_spell` (50) | `game_creature_template` (30) | `game_quest_template` (36) | `game_spell_effect` (21) |
| --- | ---: | ---: | ---: | ---: | ---: |
| Importer column list | 80 | 50 | 30 | 36 | 21 + 21 (fishing rows, `spell.rs:1721`) |
| Importer positional `VALUES` | 80 | via `columns()` | 30 | 36 | via `columns()` |
| Importer Base Snapshot struct and `columns()` (`spell_snapshot.rs`) | – | 50 + 49 | – | – | 20 + 19 |
| Importer row construction (`spell.rs:942`, `:292`) | – | 50 | – | – | 20 |
| `T::blank()` in the Module | 80 | 49 | 29 | – | 19 |
| Delta `*_COLUMNS` (`schema.rs`) | 58 | 48 | 29 | 35 | 17 |
| Delta `column_has_default` | 1 | 24 | 3 | 15 | 2 |
| Delta applier arms | 58 | 47 | 29 | 35 | 17 |
| Operator DTO | 80 | – | 26 | – | – |
| `datascripts/lib/schema.ts` | – | 48 | – | – | 17 |
| `import_sql_defaults.txt` | 21 | 24 | 3 | 15 | 2 |
| **Restated names** | **458** | **439** | **179** | **172** | **175** |

The five tables carry 1,423 restated column names. Across the whole importer there are 87
hand-written column lists with 743 names, outside tests.

**Decision 1:** this inventory is the scope. Writers not listed here, such as Character Migration
and Transfer, are out of it.

## 2. One description of a row

The description needs a column's name, type, declared default and order.

| Option | For | Against |
| --- | --- | --- |
| A. `module/build.rs` parses the struct fields and emits metadata | `build.rs` already scans every `#[table]` and its `cfg` gates | A second Rust parser. It cannot evaluate defaults such as `#[default(ALL_PLAYABLE_CLASS_MASK)]` and would read field types as text |
| B. A derive on each row struct | Typed output | A new proc-macro crate and an attribute on every world-data struct, repeating what `#[table]` already derives |
| C. The row struct as SpacetimeDB reflects it | No new parser. Inside the Module, `SpacetimeType` gives names, types and order. `TableInternal::get_default_col_values` gives defaults. Outside it, the published Module definition carries the same facts with `default_values`, and `fixture_rows.rs:32` already reads them | `get_default_col_values` is `#[doc(hidden)]` in SpacetimeDB 2.14 and needs rechecking on every upgrade, like the `canonical` ports today |
| D. Move row structs into a crate the importer also links | The importer encodes typed rows | `#[table]`, the generated table catalogue and the Package API's `crate::tables` paths all assume the Module crate. Unverified that a table can register from a dependency |

Choose **C**. `build.rs` grows only a generated dispatch: table name to row type, for each table
`lyracore_package_delta::Table::ALL` names, from every `#[table]` declaration, catalogued or not.
`game_quest_flags` is kept out of the table catalogue with `outside_table_catalog!` and is still
claimable. Everything else reads the reflected type:

- **Inside the Module**, a partial write serialises the stored row with
  `sats::algebraic_value::ser::value_serialize`, replaces the named elements, and decodes the row
  again through `ValueDeserializer`. A name the row lacks, or a value of the wrong type, refuses
  the write. Both functions exist in `spacetimedb-sats` 2.14 (`algebraic_value/ser.rs:13`,
  `de.rs:10`). Step 4 starts with a spike that proves them in WASM. If the spike fails, option A
  generates the setters instead. Nothing else in this ADR changes.
- **Outside the Module**, the importer and the native checks read the published definition they
  already fetch.
- **Offline**, `lyracore-package-delta` and Datascripts have no Module to ask. A Module test writes
  `crates/lyracore-package-delta/src/claim_columns.rs` and `datascripts/lib/claim-columns.json` from
  the reflected rows. It fails when the checked-in files differ, and rewrites them when
  `LYRACORE_BLESS=1` is set. Both are generated files; nobody edits them.

What a Claim may name stays a choice about Package API policy, so it stays hand-written. It becomes
a short list of the columns a Package may *not* claim on each table, kept beside `Table` in
`schema.rs`. Today an allow-list names every column a Package may claim.

| Disappears | Stays |
| --- | --- |
| 371 `column(..)` lines and `column_has_default` in `schema.rs` (generated instead) | `Table`: names, families, keys, spatial routing, update-only tables, identifier bands |
| 370 applier arms in `module/src/package_import/*.rs` | Per-family Gates in `package_import/*.rs`: presence, references, Package range clears |
| `import_sql_defaults.txt` (after step 8) | The `#[default]` on each struct, the one statement of a default |
| The hand-written column maps in `schema.ts` (generated instead) | `schema.ts` key names and the camelCase mapping the generated typings need |
| The bodies of `ItemTemplate::blank`, `Spell::blank`, `SpellEffect::blank` and `CreatureTemplate::blank`; the names stay and call `world_rows::defaulted::<T>(key)`. Each body shrinks to the fields that differ from the declared default or that `defaulted` cannot know: `name`, `Spell::blank`'s `gcd_ms` 1500 and `gcd_category` 133, and `SpellEffect::blank`'s `spell_id` and `effect_index` | The `item_fields!` and `creature_fields!` DTOs, unless Decision 7 moves them |
| Base Snapshot structs `SpellHeaderRow` and `SpellEffectRow`, and their `columns()` (generated instead) | The Base Snapshot file format |

**Decision 2:** option C, with option A as the fallback if the spike fails.

**Decision 3:** every non-key column of a claimable table may be claimed, unless the table's
exclusion list names it. The 21 non-key `game_item_template` columns that cannot be claimed today,
such as `spellcharges_1` through `spellcharges_5`, become claimable.

**Decision 4:** a Package insert may omit any column with a declared default. Today only the
columns in `column_has_default` may be omitted. Every artifact that parses today still parses.

**Decision 5:** the offline catalogue is a generated, checked-in file. The alternative is to have
`lyracore-delta-check` read a Module definition file.

## 3. One loader

The [Row Loader](../../CONTEXT.md#realm-topology) is one Module path,
`module/src/world_rows.rs`, with two operations on a table's row type: write a full row, and set
named columns on a stored row. Every world-data writer goes through it. Each keeps its own public
entry and its own Gates, so no caller can borrow another's Gates:

| Caller | Public entry | Gates kept explicit | Transaction |
| --- | --- | --- | --- |
| Base import | New `load_rows(family: String, table: String, mode: LoadMode, rows: Vec<u8>)`. `clear` for a table's first batch, `insert` after it. The spell family's single-key and per-spell deletes (`spell.rs:1717`, `spell.rs:1772`) need a mode that step 5's second pull request adds | Operator; the table belongs to the named Import Family; `Clear` keeps the bounds the importer's `DELETE`s use now, such as `entry < OPERATOR_TEMPLATE_ID_FLOOR` (`world_import.rs:1962`), moved into the Module; the hooks that run today, such as `population::check_definitions` and despawns before spawns | One batch, ≤ 1 MiB of BSATN |
| Package Delta apply | `apply_package_deltas(family, packed)`, unchanged | Claim trace, update-target presence, references, Package range clear, provenance | The whole family, unchanged |
| Operator Content API | `operator_apply_*_edits`, unchanged | Operator Template Range, field Gates, edit limits, world effects such as refreshing wearers | One batch, unchanged |
| Seeds | `init`, `debug_repair_after_publish` | None beyond the import check in `seed_curated_content` | Unchanged |

`rows` is the BSATN encoding of `Vec<Row>`. `bsatn::from_slice` does not check trailing bytes
(`bsatn.rs:47`), so the loader decodes with `from_reader` and refuses a payload with bytes left
over. The importer encodes each row by name against the published typespace. A name the published
Module lacks refuses the run before its first write. A column the importer leaves out takes its
published default, or refuses when it has none. These are the guarantees `in_table_order` gives
SQL today, moved from text to typed values.

Packed-string reducers for spawns and models become `load_rows` tables. Terrain and navigation
rows go as BSATN into Geometry Generations instead (step 7). A table whose rows carry runtime
columns keeps a hook that fills them. The importer names those columns as zero, because a
`Timestamp` such as a spawn's `respawn_at` has no published default, and the hook refuses any
other value before it sets them (`load_spawns` in `creatures/spawn.rs`). EventAI definitions keep their own reducers: their rows are nested
payloads the Package Delta format already keeps out of scope.

What happens to [danger zones](../danger-zones.md) §1 item 2:

| Trap | After this ADR |
| --- | --- |
| SQL `INSERT` is positional and ignores the names it lists | Only test and native-check writers still use SQL `INSERT`. The importer does not |
| `in_table_order` in the importer and `Standalone::assert_sql` | Stays in test support only |
| `import_sql_defaults.txt` | Goes. Both test writers fill defaults from the published definition |
| The two `canonical` ports (Rust and Python) | Stay while SQL test writers exist; recheck on SpacetimeDB upgrade |
| `Direct SQL INSERTs must supply …` (`data-ingestion.md`) | Goes |
| A new column goes at the end with `#[default]` | Stays: it is SpacetimeDB's migration rule |
| Native reducer BSATN layouts must match | Stays. `load_rows` is not a native reducer, and its `rows` bytes are encoded against the published typespace, so they cannot drift from the Module they reach |

**Decision 6:** `load_rows` for the base import only. Package apply and Operator edits keep their
public reducers and share the Row Loader internally. The alternative is one public reducer that
takes the caller kind as an argument.

**Decision 7:** whether item and creature Operator edits move to full rows, as spell edits already
do. That removes `item_fields!` and `creature_fields!` but changes their reducer arguments, so the
World Editor changes with it (step 9). Without it the two DTOs stay.

## 4. Transport

1. Build and run the importer in release mode. `import-world.sh` lines 15 and 18 and
   `import-world-sql-test.sh` change. This step needs no design.
2. Replace every `spacetime` subprocess in `importer/src/shard.rs` with one HTTP client to the
   node, as `crates/lyracore-test-support/src/http.rs` already does for schema, SQL and calls.
   Read the schema once from `/v1/database/<db>/schema?version=10`. The importer then needs no
   SpacetimeDB CLI; `import-world.sh` still calls it for its own checks.
3. Send `load_rows` arguments as BSATN in batches of about 1 MiB. In a SpacetimeDB 2.13 checkout,
   not the pinned `7c3ee551`, the public HTTP call route takes JSON only
   (`client-api/src/routes/database.rs:192`), and a WebSocket message may be 32 MiB
   (`routes/subscribe.rs:269`). Step 5 rechecks both at the pin. JSON carries the bytes as an
   encoded `Vec<u8>`, which at least doubles the body and still needs one request per MiB. If
   that cost shows, the WebSocket `v1.bsatn.spacetimedb` protocol carries them raw
   (`client-api-messages` 2.14, `websocket/v1.rs:24`).
4. Stage terrain and navigation in Geometry Generations, as vmap already does: stage and append in
   many transactions, then check the generation and make it active in one. Readers resolve the
   active generation per map. Activation discards the generation it replaces, and bounded calls
   after it delete that generation's rows, since one transaction cannot delete a large generation.
   A failed terrain import then leaves the old terrain active instead of a half-cleared table.

Calls for a full-world import, from the code and the
[port census](../../conformance/vmangos-port-census/README.md) plan counts:

| Stream | Rows | Before | After |
| --- | ---: | --- | --- |
| SQL tables | 1,989,315 | ≥ 3,979 `spacetime sql` processes at 500 rows each, about 4,500 once wide rows hit 32 KiB; one `describe` per SQL batch | About 125 `load_rows` requests for these rows and both spawn rows below together: 2.11 M rows at about 60 B, 1 MiB each |
| Creature spawns | 65,969 | 264 `spacetime call` | In the row above |
| GameObject spawns | 55,152 | 221 `spacetime call` | In the row above |
| Package Delta, stamps | – | 13 Package families, one stamp per Import Family | Unchanged, over the one connection |
| Terrain | ≤ 2,097,152 cells (two full 64 × 64 tile grids) | cells ÷ 24, at most 87,382 processes | cells × about 600 B ÷ 1 MiB, at most about 1,200 requests |
| Navigation, vmap | Unknown | bytes ÷ 28,000 | bytes ÷ 1 MiB |
| Processes started | – | One per call above | One importer |

`game_creature_loot` alone is 1,595,242 of the SQL rows. What I could not count: the number of ADT
tiles the client holds for each continent (terrain is bounded only by the full grid above), the
navigation and vmap byte totals, the EventAI and model batch counts, and real BSATN row sizes. The
census counts are plans from the committed census, not a fresh import. Steps 3 and 5 print the
before and after counts on a real import.

**Decision 8:** HTTP first; WebSocket only if a measurement asks for it.

**Decision 9:** Geometry Generations for terrain and navigation.

## 5. Contracts that must not break

| Contract | How it holds |
| --- | --- |
| [Package Delta format](../package-delta-format.md) | Version 1 JSON is unchanged, and the Module still parses and traces it. Decisions 3 and 4 only widen what parses. The format document's sentences on `column_has_default` and the claimable column list change with step 4 |
| [Package API](../package-api.md) | Table accessors and row types keep their names and `crate::tables` paths. No row struct changes, and its compatibility promise excludes row layouts of tables a Package does not own. More claimable columns is growth by addition, so the version stays. The Rust Packages in the packages repository that construct row types are unaffected |
| [Operator Content API](../operator-content-api.md) | Every reducer and argument type stays. The World Editor needs no change unless Decision 7 is accepted |
| [ADR 0001](./0001-ship-tools-not-data.md) | Rows are encoded on the Operator's machine from the Operator's files and sent to the Operator's Shard. Nothing new is stored in git or compiled into the Module |
| [ADR 0003](./0003-parse-world-data-never-execute.md) | The importer still parses, checks before its first write, and fails on a changed shape. Rows now go through Module Gates instead of SQL, which is closer to "writes them through the Module". A template family still clears and reloads as a unit, and a rerun still repairs it |
| [ADR 0008](./0008-per-feature-cross-shard-retries.md) | Retired terrain and navigation tables cannot be dropped. They keep their declarations until every Shard has emptied them ([legacy terrain](../danger-zones.md#legacy-terrain)) |

## 6. Alternatives considered and rejected

- **World data baked into the WASM.** It compiles Blizzard-derived and GPL data into the Module,
  which [ADR 0001](./0001-ship-tools-not-data.md) forbids. Every publish would carry the whole
  world, and Package Deltas and Operator edits would still need tables, so two copies of each row
  would disagree.
- **Template blobs decoded once per Module instance.** A Module instance cannot tell when another
  instance, an Operator edit or a Package apply changed the blob, so a cache could serve stale
  templates. The World Editor and the client item queries read rows, not blobs. Decode cost has
  not been measured as a bottleneck.
- **A Host-side spatial store for terrain, navigation and vmap, served through a Host function.**
  SpacetimeDB's WASM ABI has no such function, so the Native Host's patch set would have to grow
  into the WASM host. A reducer would read state that is not in the commitlog or snapshots, so
  Rollback and replay would see different terrain. Height, line of sight and walkability feed
  Gates, which [ADR 0006](./0006-relay-motion-in-the-native-host.md) keeps in the Module.

## 7. Costs and counts

| Step | Hand-written lines or names removed | Added |
| --- | --- | --- |
| 1 Release importer | – | – |
| 2 Vmap fix and clear-first reducers | About 50 lines (`vmap.rs:668`–`720`) | Deletes superseded generation rows |
| 3 One HTTP connection | `spacetime` invocations in `shard.rs` (239 lines; about 120 change) | An HTTP client, about 100 lines, shared with test support |
| 4 Reflected rows | 370 applier arms; 371 `column(..)` lines and the 74 lines (59 names) of `column_has_default`; 65 `schema.ts` entries; 174 field names from the bodies of four `blank()` constructors | `world_rows.rs`, the catalogue test, generated files, exclusion lists: 114 struct columns across the 45 claimable tables are not claimable today, keys included |
| 5 `load_rows` | 87 column lists (743 names) and their positional `format!`s; `push_insert`; spawn and model parsers (114 Module lines) and their packers | `load_rows`, an importer row builder, about 400 lines in all |
| 6 Spell Base Snapshot | `SpellHeaderRow`, `SpellEffectRow` and `columns()` (138 names) | Generated spell row structs; one exception, the packed effect `id` |
| 7 Geometry Generations | Clear-first terrain and navigation reducers and their parsers (153 Module lines: 84 terrain, 69 navigation) | Generation tables for terrain and navigation |
| 8 Test writers | `import_sql_defaults.txt` (122 lines); defaults in `sql_defaults.py` | Defaults from the published definition in `host.py` |
| 9 Full-row Operator edits (optional) | `item_fields!` and `creature_fields!` (106 names) | New reducer versions; a paired World Editor change |

For the five tables above, restated names fall from 1,423 to 323 after step 8: the importer's
one name per column it fills, plus the item and creature DTOs. Step 9 takes them to 217. The line
counts for steps 3, 4 and 5 are estimates from the files named; the rest are counted.

## 8. Steps

Each step is one pull request that merges on its own. The steps that need no design come first.

1. **Build the importer in release mode.** Owns `importer/scripts/import-world.sh`,
   `importer/scripts/import-world-sql-test.sh` and the `target/debug` path in
   `docs/data-ingestion.md`. Tests: `import-world-sql-test.sh`. Operator: none.
2. **Delete superseded vmap generations, and remove `import_vmap_chunks`.** Owns
   `module/src/vmap.rs` and `docs/operations/vmap-rollout.md`. Tests: the vmap unit tests and a
   durable test that activates two generations and counts chunks. Operator: rows of generations
   discarded before the upgrade stay until the Operator calls the reducer this step adds to delete
   them, once after publish.
3. **One HTTP connection for the importer.** Owns `importer/src/shard.rs`, a shared HTTP module
   moved out of `crates/lyracore-test-support/src/http.rs`, and the importer's CLI flags. Tests:
   importer unit tests against a local listener that records each request;
   `importer/tests/items_reimport.rs`. Operator: none; the flags stay the same.
4. **Reflected rows.** Owns `module/src/world_rows.rs`, the generated dispatch in `module/build.rs`,
   `module/src/package_import/*.rs`, `crates/lyracore-package-delta/src/schema.rs` and its generated
   `claim_columns.rs`, `datascripts/lib/schema.ts`, `docs/package-delta-format.md` and
   `docs/module-build.md`. The `blank()` constructors keep their names and call
   `world_rows::defaulted`, so call sites and Packages do not change. Starts with the WASM spike.
   Tests: `module/tests/package_delta_references.rs`, the Package Delta crate tests, the catalogue
   test, `datascripts` `bun test` and `tsc --noEmit`. Operator: none; Package Deltas replay
   unchanged. Done in [#1470](https://github.com/LyraCoreProject/LyraCore/pull/1470).
5. **`load_rows` for the base import.** Owns `module/src/world_rows.rs` (the reducer), the importer
   family builders that call `push_insert`, the spawn and model packers and the Module parsers they
   feed, and `docs/data-ingestion.md`. Tests: importer unit tests on encoded rows,
   `importer/tests/items_reimport.rs`, `module/tests/full_world_eventai.rs`, the native checks that
   import a world. The packed-string reducers go in the same pull request. Operator: publish, then
   import with the matching importer; stored rows stay valid, so no reimport is needed.
   Split by family group: the first pull request adds `load_rows` and the row builder and moves
   the `items` family; the second moves the client catalogues (`dbc`, `--talents`, `globals`);
   the third moves the world families without composite columns (`loot`, `gossip`, `quests`,
   `trainers`, `casts`, `spellmeta`, the `creature-ai` tables outside EventAI and `pets`); the
   fourth moves the `creatures`, `gameobjects` and `events` families, whose population selections
   and Game Event statuses the importer only clears, so no row needs array or enum encoding; the
   fifth moves the `spell` family and adds the `scoped` `LoadMode`, whose first batch deletes only
   the owned rows of the keys it lists, for `--only` spells, Forms and spell groups; then the
   spawns and models, which removes the packed-string reducers. The
   reducer takes the Import Family as its first argument, `load_rows(family, table, mode, rows)`,
   because two families load disjoint slices of one table (`game_start_item`: the `dbc` family
   below id 1,000,000, the `globals` family from it). SpacetimeDB 2.14 publishes `LoadMode`'s
   variants as `clear`, `insert` and `scoped`, and column names in snake case (`value_1`, where the SQL
   statements wrote `value1`). A spawn's runtime columns, its timers among them, travel as zero,
   and the spawn arms set them from the Realm Clock as the packed reducers did; the encoder sends a
   `Timestamp` as its microseconds. With the last SQL writer gone, `import_sql_defaults.txt` went
   too. The EventAI definition and relay definition reducers keep their packed strings, as §3
   decides. No native check imports a world. Done in
   [#1473](https://github.com/LyraCoreProject/LyraCore/pull/1473),
   [#1474](https://github.com/LyraCoreProject/LyraCore/pull/1474),
   [#1486](https://github.com/LyraCoreProject/LyraCore/pull/1486),
   [#1497](https://github.com/LyraCoreProject/LyraCore/pull/1497),
   [#1501](https://github.com/LyraCoreProject/LyraCore/pull/1501) and
   [#1503](https://github.com/LyraCoreProject/LyraCore/pull/1503).
6. **Spell Base Snapshot from reflected rows.** Owns `importer/src/spell_snapshot.rs` and
   `importer/src/spell.rs`. Tests: the snapshot tests in `spell.rs` and the `datascripts` tests.
   Operator: none. The catalogue test that writes `claim_columns.rs` also writes
   `importer/src/spell_rows.rs`: the `game_spell` and `game_spell_effect` rows as typed structs
   with every reflected column, less the effect's packed `id`, which the importer derives from the
   spell and the index. The Base Snapshot writes their claimable columns, so it names exactly what
   `claim-columns.json` lists, and `load_rows` gets every column. A new column stops the importer
   from building until the spell import sets it. The snapshot from the pinned World Source did not
   change by one byte. Done in [#1507](https://github.com/LyraCoreProject/LyraCore/pull/1507).
7. **Geometry Generations for terrain and navigation.** Owns `module/src/terrain.rs`,
   `module/src/nav.rs`, `module/src/geometry_generation.rs`, `importer/src/terrain.rs`,
   `importer/src/nav.rs`, `import-world.sh` and [danger zones](../danger-zones.md). Tests: terrain
   and navigation unit tests, `module/tests/terrain_generation.rs`, `module/tests/zone_transition.rs`,
   `module/tests/fatigue.rs`, `module/tests/go_collision.rs`, `module/tests/navigation_generation.rs`.
   Done in two pull requests, terrain first: [#1492](https://github.com/LyraCoreProject/LyraCore/pull/1492)
   and [#1495](https://github.com/LyraCoreProject/LyraCore/pull/1495).
   The terrain one: one lifecycle for both kinds (`stage_geometry_generation`,
   `activate_geometry_generation`, `discard_geometry_generation`) and `append_terrain_cells`, which
   takes BSATN through the importer's HTTP client in `LOAD_BATCH_BYTES` batches. Activation writes
   three rows whatever the map's size and bumps the navigation revision once; discard deletes in
   bounded batches. A map with no active terrain generation still reads `game_terrain_chunk`, so a
   publish without a reimport keeps the Shard's terrain instead of leaving it without any; the
   terrain import deletes a map's legacy rows once its generation is active, and a later release
   deletes their declarations ([legacy terrain](../danger-zones.md#legacy-terrain)). Operator:
   publish; reimport terrain in a maintenance window
   ([terrain rollout](../operations/terrain-rollout.md)). The navigation one adds kind code 1,
   `append_navigation_cells` and `remove_legacy_navigation` on the same lifecycle, with the same
   legacy read of `game_nav_chunk` ([legacy navigation](../danger-zones.md#legacy-navigation)).
   Each activation is a moment running units see navigation change, once per map. A terrain
   activation marks the map's Navigation Coverage stale, and the terrain import derives it again
   from the new heights ([data ingestion](../data-ingestion.md#navigation-coverage)).
8. **Test writers off the defaults file.** Owns `crates/lyracore-shared/src/import_sql.rs`,
   `import_sql_defaults.txt`, `crates/lyracore-test-support`, `native-host/host.py`,
   `native-host/sql_defaults.py` and danger zones §1 item 2. Tests: every durable test and native
   check that writes fixture rows. Operator: none. Done: `assert_sql`, `insert_row` and `host.sql`
   read defaults from the published definition, once per database. The file (133 lines) and its
   importer reader stay for the SQL families not yet on `load_rows`, and go with step 5's last pull
   request.
9. **Optional: full-row Operator item and creature edits.** Owns
   `module/src/operator_content/items.rs`, `creatures.rs` and `docs/operator-content-api.md`, paired
   with a World Editor branch. New reducers sit beside the old ones until the `.lyracore-editor-rev`
   pin moves. Tests: `module/tests/operator_items.rs`, `operator_creatures.rs`,
   `native-host/operator_items.py`, `operator_creatures.py`. Operator: update the World Editor with
   the Realm.

## Decisions

1. Section 1's inventory is the scope.
2. One description is the reflected row type, with `build.rs` setters as the fallback.
3. Claimable columns become every non-key column minus a per-table exclusion list.
4. A Package insert may omit any column with a declared default.
5. The offline column catalogue is a generated, checked-in file.
6. `load_rows` serves the base import only; the other writers keep their reducers and share the
   Row Loader.
7. Whether item and creature Operator edits move to full rows, with a World Editor change.
8. The importer talks HTTP to the node; WebSocket BSATN only if measured.
9. Terrain and navigation move to Geometry Generations.

## Bug found while checking

`activate_vmap_generation` (`module/src/vmap.rs:400`) marks the previous active generation
`DISCARDED` but keeps its chunks, receipts, indoor cells and coverage.
`discard_vmap_generation` (`vmap.rs:415`) returns early for a `DISCARDED` generation, so no reducer
ever deletes those rows. Each vmap reimport of a map leaves the previous generation's rows in the
Shard. Step 2 fixes it.
