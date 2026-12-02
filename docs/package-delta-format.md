# Package Delta format

The **Package Delta** artifact and the claim conflict tracer.

A Package Delta is the durable record of what one Package changes in the base data tables. It names
the Package, the source it was generated from, and one claim per row: the table, the typed
primary key, the operation, and the columns the Package sets there. A base import replaces whole
data families, so a Package's row edits have to be a replayable artifact rather than a one-shot
edit that the next import silently reverts.

This library is pure and deterministic. It reads no files, keeps no state, reads no clock, and
writes nothing. It parses, canonicalizes, and traces; applying a delta to a shard is a separate
concern. The crate also ships `lyracore-delta-check`, a command that reads named artifact files
and prints the plan they form. File access lives in the command.

# The artifact

```json
{
  "version": 1,
  "package": "example.sharper-fireballs",
  "source_hash": "0000000000000000000000000000000000000000000000000000000000000000",
  "claims": [
    {
      "table": "game_spell",
      "key": { "spell_id": 133 },
      "operation": "update",
      "fields": {
        "cooldown_ms": { "type": "u32", "value": 1500 },
        "family_flags": { "type": "u64", "value": "18446744073709551615" }
      }
    },
    {
      "table": "game_spell_effect",
      "key": { "spell_id": 133, "effect_index": 0 },
      "operation": "update",
      "fields": { "base_points": { "type": "i32", "value": 120 } }
    }
  ]
}
```

Every value states its type. An unsigned 64-bit value is a decimal **string**, because a JSON
number loses precision above 2^53 and would come back silently wrong. A `game_spell_effect` key
names the spell and the effect index; the packed durable key
(`(spell_id << 2) | effect_index`) is derived, never authored.

# What it refuses

Unknown versions, tables, columns, type tags and malformed keys fail at `PackageDelta::parse`,
before an applier sees the artifact. So does row deletion: uninstalling a Package replays the
affected families without its claims, and there is no pre-image a delete could be undone from.
An `update` names only the columns it changes. An `insert` names every claimable column that has
no `#[default]` on the Module's row struct, and may omit any column that has one; the row then
takes that declared default. `Table::column_has_default` says which columns those are. The four
loot tables' `min_count` is one: an omitted or zero `min_count` keeps the stack fixed at `count`,
and a nonzero one drops a stack from `min_count` through `count`. An apply refuses a loot row whose
final `min_count`, after its claims meet the stored row, is above its `count`.

# Claimable columns

`Table::columns` lists the columns a Package may claim, in stored order. They are generated: the
Module test `world_rows::catalogue::the_claim_column_catalogue_matches_the_reflected_rows` reads
each claimable table's row as SpacetimeDB reflects it (the Row Loader,
[ADR 0011](adr/0011-load-world-data-through-one-row-loader.md)) and writes
`crates/lyracore-package-delta/src/claim_columns.rs` and `datascripts/lib/claim-columns.json`. It
also writes `importer/src/spell_rows.rs`, the `game_spell` and `game_spell_effect` rows the spell
import builds; the Base Snapshot holds their claimable columns. It fails when a checked-in file
differs from the Module and rewrites them when `LYRACORE_BLESS=1` is set; nobody edits them. A
new column on a claimable table becomes claimable, with its declared default, once the files are
blessed. A new `game_spell` or `game_spell_effect` column also stops the importer from building
until the spell import sets it, and the next Base Snapshot carries it.
Since [#1470](https://github.com/LyraCoreProject/LyraCore/pull/1470), 31 more columns are claimable
and an insert may omit any column with a declared default. An artifact that claims one of those
columns, or omits a column that became defaulted, needs a Module and a `lyracore-delta-check` built
from that change or later; an older one refuses it at parse.

Every column of the row is claimable except its key columns (the primary key and
`Table::is_key_column`) and the columns `Table::unclaimable_columns` names. A claimable column
must have one of the format's eight value types (`u8`, `u16`, `u32`, `u64`, `i32`, `f32`, `bool`,
`string`); the test refuses any other type until the table excludes the column. The exclusions,
and why:

- `game_spell.max_duration_ms` and `game_spell_effect.points_per_combo`: the combo-point scaling
  of finishers is kept out of the Package API, and the Datascript field types leave both out.
- `game_creature_spawn.respawn_at`, `despawn_at` and `life_seq`: a spawn's lifetime belongs to the
  running Shard. `instance_id` and `source_guid` mark the copy of a spawn an Instance makes.
- `game_gameobject.created_at`, `respawn_at_micros` and `despawned`: the running state of a
  placed object. `instance_id` marks an Instance's copy. `grid_x`, `grid_y` and `cell` derive from
  the coordinates in the same write.

Some claimable columns carry a meaning their name does not: a profession's `game_trainer_spell`
`spell_id` is a synthetic marker, not a `game_spell` reference; race 0 and class 0 in
`game_createinfo_spell` and `game_createinfo_action` are wildcards; and `action_type` selects
whether a `game_createinfo_action` `action` names a spell, an item or a macro.

# What it traces

`trace` merges the claims of several Packages. Different columns of one row merge. The same
column, or two inserts at one primary key, is a `ClaimConflict` naming both Packages and the
exact claim. There are no priority numbers: the tracer reports that a human has to choose.

# Import Families

Every claimable table belongs to one Import Family, the unit a base import clears and reloads
and the unit an apply runs for. `Table` is one closed enum with its variants grouped by
family, and `Table::family` names the owner, so an applier called for one family can tell that
a claim belongs to the import it is running. This build's catalogue is the spell, item, quest,
loot, cast, trainer, gossip, globals, spellmeta, creatures, gameobjects and creature-ai
families. `game_creature_quest`/`game_gameobject_quest` (quest givers) and
`game_creature_loot`/`game_npc_vendor` (creature-scoped loot and vendor stock) are out of it.
So is `game_start_item`, which two importer passes own between them, `game_creature_waypoint`,
which carries no map to route by, and the two gameobject pool tables, which no base import
writes. So are the `EventAI` definition tables, whose rules are a nested payload no scalar column
shape can state: a Package Delta claims typed rows, never a script blob. See
`Table::columns`, `LOOT_FAMILY`, `GLOBALS_FAMILY`, `CREATURE_FAMILY`,
`GAMEOBJECT_FAMILY` and `CREATURE_AI_FAMILY` for why.

# Spatial claims and routing

Two tables are SPATIAL: `game_creature_spawn` and `game_gameobject`. Their claims carry the map
in the primary key rather than in a column, and `PrimaryKey::map_id` reads it. A spatial claim
applies only when the World Import Scope of the import owns that map; the importer filters with the
scope it already builds for the base import, so this crate only has to state which map a row sits
on. Every other table is a global catalogue that an import loads whole.

A spawn's durable guid is derived from the key, never authored: `game_creature_spawn` packs its
creature template and spawn identifier into one guid, `game_gameobject` its spawn identifier
alone. The map is not part of either guid, which is why it is identity for routing and not a
claimable column: a Package cannot move a placed row onto a map outside the import scope.

Most tables permit insert and partial update. Six are update-only, because their primary key
names something no Package may invent: a creature template (`game_creature_cast`,
`game_gossip_menu`), a race, class or level the client fixes (`game_class_level_stats`,
`game_level_stats`, `game_start_position`), or an `AreaTrigger.dbc` trigger id
(`game_areatrigger_teleport`). `DeltaError::InsertNotSupported` refuses every insert on those
at parse time, regardless of identifier.

# Identifier policy

An inserted row must sit in its family's Package identifier band, which no client and no import
can reach. `ids.rs` holds each band as `PACKAGE_<FAMILY>_ID_FLOOR`..=`PACKAGE_<FAMILY>_ID_CEIL`, and
`docs/package-api.md` lists them with the column each band checks. `game_spell_chain` and
`game_spell_proc_event` key on a spell identifier rather than one of their own, so an insert there
takes the Package spell band. Updates can tune imported rows, but every operation refuses
fixture-reserved identifiers. See `ids` for the bands and their formulas.

# The other artifact

`script` holds the **Script Artifact**: the whole Runtime Scripts one Package ships. It is a
second kind rather than more tables in the claim schema because a Runtime Script has no base
import behind it, so a Package owns the whole row and two Packages meeting on one is a collision
rather than a merge.

Both kinds live in one Package's generated directory, so a reader that walks `*.json` meets
both. `artifact_kind` reads the root `kind` member alone and says which is which; each
parser refuses the other kind by name rather than complaining about its members.
