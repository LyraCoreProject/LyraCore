# Importing the world

A new Realm has an empty world, with no creatures, objects or quests, until `lyracore import` fills it.

The world data is not in this repository and never will be.
[ADR 0001](./adr/0001-ship-tools-not-data.md) records why. You build it on your own machine from
two sources:

- the [vmangos](https://github.com/vmangos/core) SQLite snapshot, which the import downloads;
- the `Data/` folder of your own 1.12.1 client.

## World Profiles

On a single Shard, `lyracore import` uses the `full-world` profile. It imports both continents, all
source maps, the creature and quest catalogues, and the available instance content. Some encounters
still lack gameplay support.

For a quicker look at the Alliance early game, use the smaller `alliance-single` profile. Run this
command in a running Realm’s project folder:

```bash
lyracore import --world-profile alliance-single --client-data /path/to/WoW-1.12.1/Data
```

`alliance-single` includes Elwynn, Westfall, Redridge, Dun Morogh, Loch Modan, Teldrassil,
Darkshore, the Deadmines and the Deeprun Tram. On a Realm that already has the full world, it replaces
that world with the smaller one.

To check the maps from the last import, run `lyracore import check`.

## Run it

The import writes to a running Realm. If the Realm is stopped, start it first:

| Setup | Command |
| --- | --- |
| Release | `lyracore start`, run in the project folder |
| Source Checkout | `./lyracore dev up`, run in the checkout |

Then run the import in the same folder:

```bash
lyracore import --client-data /path/to/WoW-1.12.1/Data
```

The command prints a licensing notice and waits for you to type `yes`. For a scripted run,
`--accept` answers this consent question in advance.

If you leave off `--client-data`, the command asks for the path once and saves your answer. You can
also save the path beforehand:

```bash
lyracore config set client-data /path/to/WoW-1.12.1/Data
lyracore import
```

Keep players out until the import finishes. The Realm still accepts logins while it loads.

## Time, memory and disk

Plan for the following:

| Resource | Allowance |
| --- | --- |
| Time | With `full-world`, 15 to 30 minutes on 8 to 12 cores, longer on fewer |
| Memory | About 4 GiB for the Realm, plus memory for the importer and your other programs |
| Free disk space | Start with 20 GiB for the project, separate from the client and the Release |

Two measured runs took 13 minutes on 12 cores and about 30 minutes on 8.

An earlier, slower run of the Release importer passed 100 checks across 39 maps and measured:

- Host peak resident memory: 3,760 MiB
- Importer memory during the content stage: up to 3,395 MiB
- Disk used by the project: 7.4 GiB

Times and sizes depend on your machine and snapshot.

During long stages, `lyracore import` prints the stage name and elapsed time every
30 seconds. You can leave it running while it processes collision geometry.

## What it does

1. Downloads and verifies the current vmangos SQLite archive by default. With `--pinned`,
   it verifies a cached file, a local copy or the pinned download.
2. Checks the client path.
3. Checks the Source Profile against the downloaded snapshot:
   - A script or condition with a value outside the profile is skipped. The
     `World Source findings` line at the end of the import counts these and names the tables.
   - The import stops if a required table or column is missing, a column has an incompatible type,
     or another table holds a value outside the profile. In the last case, try
     `lyracore import --pinned` and report the error with the snapshot commit.
4. Loads world content, terrain, navigation and collision geometry.
5. Loads talents and, for `full-world`, supplemental class trainer offerings.
6. Checks the global catalogues, the starting areas, caster spells and the Deadmines.
   For `full-world`, it also checks that spatial data stays within the selected maps.

## If an import fails

A failed stage stops the import and names what it was loading. Fix the cause and run the import
again. Each family of content is cleared and reloaded, so a second run repairs a partial one.

If the first import of a Release Realm failed after it stored collision geometry, the next import
leaves collision off. To turn it on, run the `approve_initial_vmap_import` command that it prints.

### Permission and archive errors

If the importer reports a permission error, point `--client-data` at a readable `Data/`
folder. If an optional patch is unreadable, use a folder view that omits that patch and leaves the
original client files unchanged. For other archive errors, use an intact client copy.

### Skipped GameObject models

The importer counts three kinds of GameObject mesh separately: empty, oversized, and unreadable
or malformed. A skipped model has no collision mesh. If more than 3% of eligible models are
unreadable or malformed, the stage stops before replacing the Realm's existing models. Empty and
oversized meshes do not count toward this limit.

## Which snapshot it uses

By default, each import fetches the SQLite archive currently attached to the
[vmangos `db_latest` release](https://github.com/vmangos/core/releases/tag/db_latest).
Upstream replaces this archive, so two imports can use different commits.

The CLI verifies the archive against GitHub's SHA-256 digest, prints the commit and records it
with the SQLite file location in `.import/vmangos/current.json`. Each import keeps its own
selection throughout the run. If GitHub rate-limits the optional commit comparison, the CLI warns
you and continues with the verified download.

Look for `World Source findings` at the end of the import. Each Shard's summary gives the
commit, the number of findings and the affected tables. For example, an unrecognized script
command can cause the importer to skip that entire script. The rest of the world can still pass
its checks. For details, review the Source Profile report earlier in the output.

### Try the pinned snapshot

Run `lyracore import --pinned` to request vmangos commit
`464179081673cfd240f7ffe7f0daf96bca0b5a70`. The commit is recorded in:

- `share/importer/vmangos.lock` in the Release;
- `importer/scripts/vmangos.lock` in a Source Checkout.

This option verifies a cached SQLite file or downloads the GitHub Actions artifact through
nightly.link. It checks the artifact's SHA-256 before extraction, and verifies the SQLite file's
SHA-256 and migration fingerprint before use.

GitHub lists December 27, 2026 as the artifact expiry date. If the artifact is unavailable, run
without `--pinned` to get the latest snapshot.

To use your own copy of the exact pinned file, run:

```bash
LYRACORE_VMANGOS_SQLITE=/path/to/mangos.sqlite lyracore import --pinned
```

The local file takes precedence over the cache. The CLI replaces the cached copy only after the
local file passes the same SQLite checks.

## What it replaces

The import clears and reloads whole families of content, so afterwards the Shard holds the
imported world. A new Realm has no world content, so import before playing. A fresh database is
empty until you import again.

A new import removes World Editor edits to spawns, patrols, gameobjects and imported creatures, items
and spells. Items, creatures and spells made in the editor stay. See
[World Editor](./world-editor.md).

A new import also removes the changes that a Package made to imported spells. Run
`lyracore packages apply --force-all` after the import to apply them again. Without `--force-all`, the
command skips them if the import used the same snapshot as before.

## Licensing

GPL-2.0 migrations from `vmangos/core` are applied on top of base data from
`brotalnia/database`, which has no license file.

## Collision geometry

The regular import includes collision geometry. To refresh only that geometry, run:

```bash
lyracore import vmaps
```

In a Source Checkout, `lyracore import` leaves collision off and prints no command. Approve the
geometry with the [vmap rollout](./operations/vmap-rollout.md). The import has already loaded the
geometry, so skip that page's Import commands.

### First import

On a fresh Release Realm, `lyracore import` turns collision on after it verifies the first world import.

To leave collision off, use `--no-vmap-approval`. To turn it off later, run the printed
`set_vmap_enabled false` command.

### Importing again or refreshing

Keep collision off during any refresh.

On a Release Realm, turn collision off before you import again, using the `set_vmap_enabled false`
command that the first import printed. The import refuses to run while collision is on. Collision
stays off after the import. Turn it back on with the `set_vmap_enabled true` command that the
import prints.

### Approving or restoring collision

If the Realm has player Characters or previous collision data,
[review the geometry](./operations/vmap-rollout.md) before you do either of the following:

- for first approval, call `approve_initial_vmap_import` with the active generation IDs;
- to restore collision, call `set_vmap_enabled true`.

## More options

To run one importer stage at a time, or to import another World Profile, see
[data-ingestion.md](./data-ingestion.md).
