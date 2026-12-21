# Importing the world

A new Realm holds a fixture: a few demo creatures, one questgiver, a gather node or two, and a
flight master with one short test route. The import replaces it with the Alliance early game:
Elwynn, Westfall and Redridge, Dun Morogh and Loch Modan, Teldrassil and Darkshore, the Deadmines
and the Deeprun Tram.

That data is not in this repository and never will be.
[ADR 0001](./adr/0001-ship-tools-not-data.md) records why. You build it on your own machine from
two sources:

- the [vmangos](https://github.com/vmangos/core) SQLite snapshot, which the import downloads;
- the `Data/` folder of your own 1.12.1 client.

Navigation and collision open each geometry archive they find, including `patch-3.MPQ` if
present. An unreadable archive stops the import even if the client tables and terrain loaded.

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

## What it does

1. Downloads one compressed SQLite asset from vmangos and verifies GitHub's digest. It does not
   clone a repository.
2. Checks the client path.
3. Checks the Source Profile against the downloaded snapshot. If it reports an `unapproved`
   value, keep the error and the snapshot commit for a bug report. A retry with the same
   snapshot and Release will fail the same check.
4. Loads the world content, the terrain, the navigation grid and collision geometry. This takes
   tens of minutes, most of it in the terrain and navigation passes.
5. Loads the class trainers' spell offerings.
6. Runs its checks: the global catalogues, the Human, Dwarf and Gnome, and Night Elf corridors,
   caster spells and the Deadmines.

A stage that fails stops the import and names what it was loading. Fix the cause and run the
import again. Each family of content is cleared and reloaded, so a second run repairs a partial
one.

## What it replaces

The import is optional. The quickstart and the wire smoke tests work on the fixture.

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
