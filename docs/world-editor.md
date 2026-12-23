# World Editor

The World Editor is [Meld](https://github.com/LyraCoreProject/Meld/tree/lyracore), a 1.12.1 map editor. Its
`lyracore` branch reads spawns, items and creatures from a Realm and saves their edits through the
[Operator Content API](./operator-content-api.md), so a moved spawn, a renamed item or a creature's
new look shows in the world at once.

## Run it

The World Editor needs a Source Checkout for now. The Official Release does not contain it, and in a
Release Project Folder `lyracore editor` says so.

```bash
./lyracore dev up        # or ./lyracore dev watch
./lyracore editor
```

`lyracore editor` builds the Meld commit pinned in `.lyracore-editor-rev` into
`.lyracore/editor/<rev>/` on first use with Meld's Makefile. That takes a few minutes and needs Git,
make, Go and Bun, and on Linux a C compiler, pkg-config and the GTK 3 and webkit2gtk 4.1 development
packages. The command names what is missing before it downloads anything. Later runs start the
installed build.

Meld starts connected to the local Realm: `http://127.0.0.1:3000`, the `lyracore` Shard, and the path
of the Owner Token in `.lyracore/native-owner-token`. Meld reads the token from that file. The client
folder is the parent of the configured `client-data` path (`./lyracore config set client-data PATH`).
These settings hold for that Meld session only and change nothing in Meld's own config.

Open a region (File › Open Region), edit its creatures and gameobjects, then press Save Spawns. The
status line says "live now" when the Realm took the edits. The Item Editor and the Creature Editor
save to the Realm the same way. While a save runs, the Saving bar reads "Updating the realm".

Game › Play Here moves the Game Login's character to the spot under the camera, and Game › Launch
starts the game there. Both call
[`operator_teleport_character`](./operator-content-api.md#character-teleport): a character in the
world is teleported, a logged-out one enters there at its next login. Game › Build Benilla builds
the Benilla client in its folder.

## With Development reload

`lyracore dev watch` publishes the Module again with `clear=false`, so the Operator claim and the
spawn rows stay. Meld keeps working across a reload. A reload changes Module code, not spawns, so
Meld does not need to read the region again.

## What a save does

Save Spawns sends the region's edits as one `operator_apply_spawn_edits` call, one transaction. A
Refusal rolls back the whole save, and Meld shows its message.

- A creature changed to another entry is deleted and created again, because its guid holds the entry.
  Its patrol moves with it. Its event links, formation, addon values and respawn range are dropped,
  and the save message says so.
- Meld takes no spawn edits, undo or redo during a save. Then it reads the region again, keeps the
  edits you left out, and clears the undo steps for spawns.
- If the Realm's answer is lost, Meld reads the region again and lists the edits to check. It does
  not send them a second time.
- A new creature's patrol goes in a second call. If that call fails, Meld says so and keeps the
  patrol for the next save.
- An edited patrol keeps the wait, facing, wander distance and script of the points you did not change.
- Fields a spawn edit cannot carry (scale, equipment and pose, wander distance, formations, pools)
  are listed as not written.
- A gameobject's respawn time and a creature's respawn range are read-only. A creature with one fixed
  respawn time can be changed.
- A region shows only the pooled gameobjects their pools rolled. Saving one moves its pool member
  within its map, so later rolls stand at the new place. Moving one to another map or deleting one
  is refused, because the import owns the pool.
- A save over the call's limits (256 edits, 4,096 waypoints) is refused. Save fewer spawns at a time.

## Item and creature saves

- An item save calls `operator_apply_item_edits` with the full template row, and the creature
  editor's Shop tab saves the vendor offers in the same call. Players who wear the item get its new
  stats, and connected clients receive the new item query response.
- The Shop tab edits each offer’s condition. The Loot tab edits conditions on death, pickpocket
  and shared skinning lists. Enter an existing condition ID or zero to clear it. Saving a shared
  skinning list affects every creature using it. Lists with equal-chance drops stay read-only
  because replacing those rows would change their distribution.
- A creature save calls `operator_apply_creature_edits` with the template, its display rows and its
  spell list. The Realm respawns the live creatures of that entry, so they come back with the edit.
- New items and creatures get entries in the Operator Template Range. Meld has no delete for either.
- A creature that uses an imported spell list shows it read-only. A creature with its own spells can be
  edited, and clearing them brings an imported list back.
- A new creature has no mechanic or school immunity, even one made from a boss, so it can be
  stunned. An edit keeps a creature's own immunity. See [creature templates](./operator-content-api.md#creature-templates).
- Fields the Realm has no column for are listed as not written. Meld's
  [client notes](https://github.com/LyraCoreProject/Meld/blob/lyracore/LYRACORE.md)
  list them.

[Item Refusals and limits](./operator-content-api.md#item-refusals-and-limits) and
[Creature templates](./operator-content-api.md#creature-templates) give the limits.

Saved edits survive a restart: the Realm rebuilds its creatures from the edited rows. They change the
live database only. A new `lyracore import` removes edits to spawns, patrols, gameobjects and imported
creatures, items and spells; items, creatures and spells made in the editor stay. To keep an edit across an
import, put it in a Package ([durability](./operator-content-api.md#durability)).

## Known gaps

- On a Realm, Meld writes its terrain and client file edits to `patch-4.MPQ`, beside the
  `patch-3.MPQ` that `lyracore client sync` writes. The terrain import does not read patches above
  `patch-2.MPQ`, so terrain edits do not reach the Realm: creatures keep walking on the old ground,
  and new water or buildings mean nothing to it. Meld says so after a compile.
- A map made with File › New World cannot be published to a Realm.
- These have no Realm support yet, and say so before you start: gameobject templates and loot, quests,
  gossip and pages, zones, portals, flight paths, graveyards, transports, lifts, and accounts and
  characters. On a Realm Meld ignores a saved VMaNGOS folder and refuses an external database, so
  nothing you save there can reach another server.

## Change the pinned build

Push the Meld commit to the `lyracore` branch of
[LyraCoreProject/Meld](https://github.com/LyraCoreProject/Meld) and write its full SHA to
`.lyracore-editor-rev`. The next `lyracore editor` builds it. Upstream's changes come in by merging
`Coldensjo/Meld`'s `main` into `lyracore`.

## Spell saves

The Spell Editor compiles each save on the host with `lyracore-importer`, then calls
`operator_apply_spell_edits`. It writes Spell.dbc and any new icon and visual rows into
`patch-4.MPQ` after the Realm accepts the save. A client patch failure leaves the Realm save
committed. Save again to retry the patch. If creating a spell reaches that failure, open the
returned id and Save it instead of creating another copy.

The `./lyracore` launcher supplies `MELD_LYRACORE_SPELL_COMPILER`, which names
`native-host/editor-spells.py`. The script runs the importer from this checkout with Cargo.
It builds on first use. This does not change the pinned `lyracore-cli`, whose
`src/cmd/editor.rs` owns the editor command. A direct Meld launch must set this variable too.
No token goes to the compiler. Meld continues to read the Owner Token from its token file and
uses it only for Realm requests.

The first read comes from the Operator's World Source, using the newest `spell_template`
row through build 5875. The launcher reads its path from `.import/vmangos/current.json`.
Set `MELD_LYRACORE_WORLD_SOURCE` to a SQLite path to select another local source. Use the source
that was imported into this Realm. Later reads use `game_operator_spell_source` in the Realm,
which commits with the compiled save. This retains server-only fields such as `customFlags`,
bonus coefficients and script names. Spell.dbc lacks these fields, and the compiled tables
cannot reconstruct the source row. Changes made outside this editor have no reconstructed source.

Meld extracts range, duration, radius and cast-time DBCs from its current client chain, including
pending files and `patch-4`, into a temporary directory in its user cache. The importer reads
that directory and the edited source rows, reuses the world import compiler, and writes JSON
on stdout. Diagnostics go to stderr. It touches no database. The standalone modes are:

```bash
native-host/editor-spells.py --read-spell-source 133
native-host/editor-spells.py --compile-spell-edits edits.json --dbc /path/to/extracted-dbc
```

Use `-` instead of `edits.json` for stdin. Input is an array of
`{ "create": false, "source": { "entry": "133", "build": "5875", ... }, "trainers": [...] }`.
`source` must contain the full row with string values. `trainers` contains the existing full
`game_trainer_spell` rows for that spell. The compiler recalculates offers in its curated trainer
range and retains World Source trainer offers, which belong to a separate Import Family.
A derived trainer wrapper needs its taught rank in the same compile batch.

SQL spell import and export are unavailable on a Realm. Creature spell lists still use
`operator_apply_creature_edits`. The VMaNGOS spell path keeps its SQL save and reload behavior.
Spell imports clear stored editor source rows for the spell ids they replace. New spells get ids
in the Operator Spell Range, 60,000 through 65,535, which a full spell import neither deletes nor
accepts from a World Source. The range stays below 65,536 because the 1.12 initial spellbook
packet carries 16-bit spell ids. A save does not change `patch-3.MPQ`.
