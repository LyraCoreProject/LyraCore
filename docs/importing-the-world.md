# Importing the world

A new Realm holds a fixture: a few demo creatures, one questgiver, a gather node or two, and a
flight master with one short test route. On a single Shard, `lyracore import` replaces
that fixture with `full-world`. This profile imports both continents, all source maps, the
creature and quest catalogues, and the available instance content. Some encounters still lack gameplay support.

For a quicker look at the Alliance early game, run this command in a running Realm’s project folder.

```bash
lyracore import --world-profile alliance-single --client-data /path/to/WoW-1.12.1/Data
```

This smaller profile includes Elwynn, Westfall, Redridge, Dun Morogh, Loch Modan, Teldrassil,
Darkshore, the Deadmines and the Deeprun Tram. Sharded Realms keep their existing profile
assignments. Run `lyracore import check` to check the maps from the last import.

That data is not in this repository and never will be.
[ADR 0001](./adr/0001-ship-tools-not-data.md) records why. You build it on your own machine from
two sources:

- the [vmangos](https://github.com/vmangos/core) SQLite snapshot, which the import downloads;
- the `Data/` folder of your own 1.12.1 client.

## Run it

The import writes to a running Realm. If it is stopped, run `lyracore start` in the Release
project folder or `./lyracore dev up` in a Source Checkout. Then run the import in that folder.

```bash
lyracore import --client-data /path/to/WoW-1.12.1/Data
```

The command prints a licensing notice and waits for you to type `yes`. Leave `--client-data` off
and it asks for the path. To remember the path:

```bash
lyracore config set client-data /path/to/WoW-1.12.1/Data
lyracore import
```

For a scripted run, `--accept` answers the consent question in advance.

The time estimate below applies to the smaller Alliance import. Allow extra time and disk
space for the full world.

## What it does

1. Downloads and verifies the current vmangos SQLite archive by default. With `--pinned`,
   it verifies a cached file, a local copy or the pinned download.
2. Checks the client path.
3. Checks the Source Profile against the downloaded snapshot. A script or condition with a value
   outside the profile is skipped and listed under `World Source findings` when the import ends.
   The import stops if a required table or column is missing, a column has an incompatible type,
   or another table holds a value outside the profile. In that last case, try
   `lyracore import --pinned` and report the error with the snapshot commit.
4. Loads the world content, the terrain, the navigation grid and collision geometry. This takes
   tens of minutes, most of it in the terrain and navigation passes.
5. Loads the class trainers' spell offerings.
6. Runs its checks: the global catalogues, the Human, Dwarf and Gnome, and Night Elf corridors,
   caster spells and the Deadmines.

A stage that fails stops the import and names what it was loading. Fix the cause and run the
import again. Each family of content is cleared and reloaded, so a second run repairs a partial
one.

## Which snapshot it uses

By default, each import fetches the SQLite archive currently attached to the
[vmangos `db_latest` release](https://github.com/vmangos/core/releases/tag/db_latest).
Upstream replaces this archive, so two imports can use different commits. The CLI
verifies the archive against GitHub's SHA-256 digest, prints the commit and records it
with the SQLite file location in `.import/vmangos/current.json`. Each import keeps its
own selection throughout the run. If GitHub rate-limits the optional commit comparison,
the CLI warns you and continues with the verified download.

Look for `World Source findings` at the end of the import. Each Shard's summary gives the
commit, the number of findings and the affected tables. For example, an unrecognized
script command can cause the importer to skip that entire script. The rest of the world
can still pass its checks. For details, review the Source Profile report earlier in the output.

### Try the pinned snapshot

Run `lyracore import --pinned` to request vmangos commit
`464179081673cfd240f7ffe7f0daf96bca0b5a70` from `share/importer/vmangos.lock`.
This option verifies a cached SQLite file or downloads the GitHub Actions artifact
through nightly.link. It checks the artifact's SHA-256 before extraction and verifies
the SQLite file's SHA-256 and migration fingerprint before use.

GitHub lists December 27, 2026 as the artifact expiry date. If it is unavailable,
run without `--pinned` for the latest snapshot. To use your own copy of the exact
pinned file, run the following command. The local file takes precedence over the cache.
The CLI replaces the cached copy only after the local file passes the same SQLite checks.

```bash
LYRACORE_VMANGOS_SQLITE=/path/to/mangos.sqlite lyracore import --pinned
```

## What it replaces

You can check that the Realm starts with the fixture. Import before playing.

The import clears and reloads whole families of content, so afterwards the Shard holds the
imported world and the fixture is gone. Publishing to a fresh database gives you the fixture
back.

## Licensing

GPL-2.0 migrations from `vmangos/core` are applied on top of base data from
`brotalnia/database`, which has no license file.

## Collision geometry

The regular import includes collision geometry. To refresh only that geometry, run

```bash
lyracore import vmaps
```

Keep collision checks off during import. After human review, the Operator calls
`approve_initial_vmap_import` on a new Realm or restores the previous setting on an existing
Realm. Follow the checks in
[operations/vmap-rollout.md](./operations/vmap-rollout.md).

To run one importer stage at a time, or to import another World Profile, see
[data-ingestion.md](./data-ingestion.md).
