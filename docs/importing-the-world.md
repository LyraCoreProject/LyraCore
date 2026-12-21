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
space for the full world. Only the first run needs to download the pinned snapshot.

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

## Which snapshot it uses

The Release pins vmangos commit `464179081673cfd240f7ffe7f0daf96bca0b5a70` in
`share/importer/vmangos.lock`. The first import downloads the vmangos GitHub Actions artifact
through nightly.link and verifies its SHA-256 digest before extraction. It verifies the SQLite
file and migration fingerprint, prints the commit and saves the file location in
`.import/vmangos/current.json`. Later runs verify the cached file again.

GitHub lists December 27, 2026 as the artifact expiry date. Keep the verified SQLite file
if you plan to import again. If the artifact is unavailable, supply your own copy of this
exact snapshot with `LYRACORE_VMANGOS_SQLITE=/path/to/mangos.sqlite lyracore import`.
The same SHA-256 check applies.

To try the current upstream snapshot, use `lyracore import --latest`. This keeps the lock
unchanged. A new snapshot can fail the Source Profile checks. Run the default import again
to return to the accepted snapshot.

## What it replaces

You can check that the Realm starts with the fixture. Import before playing.

The import clears and reloads whole families of content, so afterwards the Shard holds the
imported world and the fixture is gone. Publishing to a fresh database gives you the fixture
back.

## Licensing

GPL-2.0 migrations from `vmangos/core` are applied on top of base data from
`brotalnia/database`, which has no license file.

## Collision geometry

```bash
lyracore import vmaps
```

Keep collision checks off during import. After human review, the Operator calls
`approve_initial_vmap_import` on a new Realm or restores the previous setting on an existing
Realm. Follow the checks in
[operations/vmap-rollout.md](./operations/vmap-rollout.md).

To run one importer stage at a time, or to import another World Profile, see
[data-ingestion.md](./data-ingestion.md).
