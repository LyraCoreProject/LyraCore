# 0004. Import world data from vmangos

## Status

Accepted, 2026-10-27. Supersedes [ADR 0002](./0002-opt-in-pinned-classic-db-pull.md) and amends
[ADR 0003](./0003-parse-world-data-never-execute.md) for SQLite.
[ADR 0001](./0001-ship-tools-not-data.md) stays unchanged.

## Context

The 1.12 conformance checks use vmangos packet traces as their reference. Using vmangos as
the World Source lets those checks compare gameplay against content from the same project.
vmangos replaces its `db_latest` release in place, so an old release asset may disappear.
The maintainer accepts that loss of byte reproducibility.

## Decision

vmangos is the sole World Source. Read `sqlite-dump/mangos.sqlite` from the current
`db-sqlite-<commit>.zip` release asset. Verify GitHub's asset digest before extraction. Keep downloads
under the ignored `.import/` directory. Open SQLite read-only with trusted schemas disabled and
read named columns with checked types. Never execute source SQL or scripts.

Select patch 10 and client build 5875 in one module. Versioned rows use the greatest eligible
revision, ranges include both endpoints, and exact-build tables require build 5875. The same
module owns forbidden-item and WOW_PATCH condition selection.

The lock records the accepted vmangos commit, the artifact and SQLite SHA-256 digests and the
migration fingerprint (the greatest migration id and the number of migrations). The Source Profile checks
consumed column names and types and approved behavior values. Count changes are informational. An admitted
import records the actual commit supplied by fetch, even when it differs from the lock.

`importer/scripts/pull-vmangos.py` performs the fetch and records the actual snapshot in
`.import/vmangos/current.json`. `vmangos.lock` records the accepted snapshot.
`importer/manifests/vmangos-1dfbc6b.json` defines the column and value contracts. Fetch verifies
integrity; the importer evaluates the Source Profile. A missing column holds back its table.

vmangos supplies world content, the server spell catalogue and its replacements for client DBC
tables. The Operator's client supplies the other tables and geometry. Each table has one source,
with one exception: `map_template` supplies Map gameplay columns, while `Map.dbc` supplies only
`internal_name`, joined by map id, for WDT and ADT archive lookup. A missing client Map row refuses
the whole Map catalogue before any rows are replaced. This keeps a missing archive name from
silently removing a map during a re-import. A configured ghost entrance must point to a selected
continent within map bounds. Dungeon releases use its horizontal coordinates to rank linked
graveyards, and corpse queries use terrain there to place the marker.

The spell Base Snapshot uses the same selected vmangos rows as the server import. Package spells
still reach the client through the player's own `Spell.dbc`. Source condition numbers translate
to LyraCore-owned kinds. Spell coefficients, custom flags and target-level rules are independently
implemented. Source code is read as a reference and never copied.

The port preserves supported behavior where vmangos supplies equivalent data. Accepted omissions
include creatures whose behavior lives in C++ AI, absent source rules and refused translations.
The generated
[per-creature ledger](https://github.com/LyraCoreProject/LyraCore/blob/886389d829c073eec7ad14cb6aa2da1dec6e3b45/conformance/unsupported-vmangos.md)
recorded causes and marked playable content. Additional unsupported source behavior appears
in the Compatibility Manifest and the unsupported behavior ledger.

A source event flag adds a quest requirement only when the scoped import emits working EventAI or
script credit. Otherwise normal objectives retain their completion path. Previously script-gated
quests 2460 and 2608 retain their gates; their unavailable scenes remain explicit gaps. Generic
script lists reached from accepted EventAI run, and so do the quest and gossip scripts a creature
starts ([script tables](../data-ingestion.md#script-tables)). Standalone event, movement and
GameObject script dispatch remains unsupported.

## Consequences

- The Operator fetches locally after consent. The notice identifies GPL-2.0 migrations from
  `vmangos/core` applied on top of base data from `brotalnia/database`, which has no license file.
  LyraCore distributes tools and no world or client data.
- A changed snapshot can stop an import until its column contract or values receive review.
  An admitted snapshot remains traceable through Import Revisions.
- Source spawn identifiers change. [Package API version 5](../package-api.md#spawn-identifiers-from-vmangos)
  requires rebuilding Spatial Claims against the new Import Revision. The maintainer owns collection tagging.
  This port does not migrate a deployed Realm.
- Generated censuses explain count and identity differences. Import floors use those measurements;
  passing a floor does not establish complete gameplay or client acceptance.
- Classic-db's reader, fixtures, fetch and Source Profile are retired. The earlier ADRs remain as
  the record of the replaced decision.
