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
command in a running Realm's project folder:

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

The 0.2.0 candidate imported the full world in 5 minutes 36 seconds on the maintainer’s test server.
For planning, these figures come from 0.1:

| Resource | Allowance |
| --- | --- |
| Time | With `full-world`, about 15 minutes on 8 cores, longer on fewer |
| Memory | 8 GiB of memory is enough |
| Free disk space | Start with 20 GiB for the project, separate from the client and the Release |

Collision geometry took about 10 of the 15 minutes.

An earlier, slower run of the 0.1 Release importer passed 100 checks across 39 maps and measured:

- Host peak resident memory: 3,760 MiB
- Importer memory during the content stage: up to 3,395 MiB
- Disk used by the project: 7.4 GiB

Times and sizes depend on your machine and snapshot.

During long stages, `lyracore import` prints the stage name and elapsed time every
30 seconds. You can leave it running while it processes collision geometry.

## What it does

1. Gets the tested vmangos SQLite snapshot from its cache, your own copy or a download, and verifies
   it. With `--latest`, it downloads the newest snapshot instead.
2. Checks the client path.
3. Checks the Source Profile against the downloaded snapshot:
   - A script or condition with a value outside the profile is skipped. The
     `World Source findings` line at the end of the import counts these and names the tables.
   - The import stops if a required table or column is missing, a column has an incompatible type,
     or another table holds a value outside the profile. This can happen with `--latest`. Report the
     error with the snapshot commit, and run `lyracore import` without `--latest`.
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

Each LyraCore version names one vmangos snapshot that it was tested with, and `lyracore import` uses
that one. This version uses vmangos commit `ead6b75560daf600249b8a91ca2e7c2ccbbbabb5` of 26 November
2026. The commit and the digests are in:

- `share/importer/vmangos.lock` in the Release;
- `importer/scripts/vmangos.lock` in a Source Checkout.

The first import downloads the snapshot's GitHub Actions artifact through nightly.link. It checks the
artifact's SHA-256 before extraction, and the SQLite file's SHA-256 and migration fingerprint before
use. Later imports in the same project folder verify the cached file and download nothing.

The CLI prints the commit and records it with the SQLite file location in
`.import/vmangos/current.json`. Each import keeps its own selection throughout the run.

Look for `World Source findings` at the end of the import. Each Shard's summary gives the
commit, the number of findings and the affected tables. For example, an unrecognized script
command can cause the importer to skip that entire script. The rest of the world can still pass
its checks. For details, review the Source Profile report earlier in the output.

### Keep your copy of the snapshot

GitHub deletes this snapshot on 24 February 2027. After that date, a new project folder cannot download
it. Your first import keeps a verified copy of about 146 MB in the project folder:

```text
.import/vmangos/<commit>-<digest>/mangos.sqlite
```

The copy is worth keeping. To use it in another project folder, run the import there with the path to
the file:

```bash
LYRACORE_VMANGOS_SQLITE=/path/to/mangos.sqlite lyracore import
```

This file takes precedence over the cache and the download. The CLI checks its SHA-256 and migration
fingerprint, then copies it into the new project folder. A different snapshot is refused. If a new
LyraCore version refuses your file, unset the variable.

If the snapshot is gone and you have no copy, use `lyracore import --latest`.

### Use the newest snapshot

`lyracore import --latest` downloads the SQLite archive that is now attached to the
[vmangos `db_latest` release](https://github.com/vmangos/core/releases/tag/db_latest). Upstream
replaces this archive, so two imports can use different commits. The CLI verifies the archive against
GitHub's SHA-256 digest. If GitHub rate-limits the optional commit comparison, the CLI warns you and
continues with the verified download.

This snapshot is not tested with your version of LyraCore, and parts of the world can be broken. One
known fault: from 27 November 2026, vmangos has new scripts for the last escort in Wailing Caverns, and
from 13 December for the one in Gnomeregan. LyraCore does not support these scripts yet.

`--pinned` selected the tested snapshot in 0.1.0. The CLI still accepts it, but it changes nothing.
You cannot combine it with `--latest`.

### An escort in Wailing Caverns or Gnomeregan does not start

In 0.1.0, `lyracore import` took the newest snapshot. If you talk to the Disciple of Naralex or to
Blastmaster Emi Shortfuse and nothing happens, your world probably comes from a snapshot with the new
scripts. Import the tested snapshot to repair it:

1. Check that `lyracore --version` prints 0.1.1 or later.
2. Read [What it replaces](#what-it-replaces). The import removes some World Editor changes.
3. Turn collision off, as [Importing again or refreshing](#importing-again-or-refreshing) describes.
4. Run `lyracore import`, then turn collision on again.

## What it replaces

The import clears and reloads whole families of content. Afterwards the Shard holds the imported
world.

A new import removes World Editor edits to spawns, patrols, gameobjects and imported creatures, items
and spells. Items, creatures and spells made in the editor stay. See
[World Editor](./world-editor.md).

A new import also removes the changes that a Package made to imported spells. Run
`lyracore packages apply` after the import to apply them again. Package scripts stay in place.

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

On a Release, the import prints the full command for the call that your Realm needs.

## More options

To run one importer stage at a time, or to import another World Profile, see
[data-ingestion.md](./data-ingestion.md).
