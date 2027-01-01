# World Editor

The World Editor is [Meld](https://github.com/LyraCoreProject/Meld/tree/lyracore), a 1.12.1 map editor. Its
`lyracore` branch reads spawns, items and creatures from a Realm and saves edits to them through the
[Operator Content API](./operator-content-api.md). A moved spawn, a renamed item or a creature's
new look therefore shows in the world at once.

## Run it

The Realm must be running. `lyracore editor` keeps running in the terminal until you close Meld or
press Ctrl+C.

### On the Official Release

The Official Release contains the editor, so there is nothing to build. In your project folder, run:

```bash
lyracore start
lyracore editor
```

On Linux the editor needs WebKitGTK 4.1. If it is missing, the command names the package to install:

| Distribution | Package |
| --- | --- |
| Debian, Ubuntu | `libwebkit2gtk-4.1-0` |
| Arch | `webkit2gtk-4.1` |
| Fedora | `webkit2gtk4.1` |

To include the editor in a Custom Release, run `lyracore build --version 0.2.0+myname --editor DIR`.
The [build command](https://github.com/LyraCoreProject/lyracore-cli/blob/main/docs/commands.md#build)
lists the files that `DIR` must contain. Without `--editor`, the Release has no World Editor.

### In a Source Checkout

```bash
./lyracore dev up        # or ./lyracore dev watch
./lyracore editor
```

On first use, `lyracore editor` builds the Meld commit pinned in `.lyracore-editor-rev` into
`.lyracore/editor/<rev>/` with Meld's Makefile. The build takes a few minutes. Later runs start the
installed build.

The build needs:

- Git, make, Go and Bun
- on Linux, also a C compiler, pkg-config and the GTK 3 and webkit2gtk 4.1 development packages

The command checks all of these before it downloads anything, and names the first one that is
missing.

### Connection settings

Meld starts connected to the local Realm:

| Setting | Value |
| --- | --- |
| Address | `http://127.0.0.1:` and the HTTP port of the project folder or checkout, 3000 by default |
| Shard | `lyracore` |
| Owner Token | the path `.lyracore/native-owner-token`; Meld reads the token from that file |
| Client folder | the parent of the configured `client-data` path (`lyracore config set client-data PATH`) |
| Meld project | `editor/` in a Release project folder, `.lyracore/editor-project/` in a Source Checkout |

Without `client-data`, Meld uses the client folder it already knows. If it knows none, it has no
client folder until you pick one.

Each Realm has its own Meld project. Meld creates it on the first start and opens it again each time,
and the maps you save go there. You can open another project that uses the same client. Meld refuses one
that uses a different client. When `client-data` is set, change the client with `lyracore config set
client-data PATH`, not in Meld's Preferences.

These settings apply to that Meld session only and change nothing in Meld's own config.

### Edit and save

1. Open a region (File › Open Part of Azeroth…).
2. Edit its creatures and gameobjects.
3. Press Save Spawns.

The status line says "live now" when the Realm has taken the edits. The Item Editor and the Creature
Editor save to the Realm the same way. While a save runs, the Saving bar reads "Updating the realm".

### Shared sessions

File › Host Session lets other people edit your open map. While a session runs, Meld accepts
connections on port 34180 on every network your machine is on, not only on `127.0.0.1`. The
connection is not encrypted. Anyone who has the code can edit the map, and your next save writes
their edits to your Realm.

Host a session only on a private network, with people you trust. Do not open or forward its port to
the internet, even though the dialog mentions it. End the session when you are done.

### Play and build from the editor

- Game › Play Here moves the Game Login's character to the spot under the camera.
- Game › Launch starts the game there.
- Game › Build Benilla builds the Benilla client in its folder.

Play Here and Launch both call
[`operator_teleport_character`](./operator-content-api.md#character-teleport). A character in the
world is teleported. A logged-out character enters the world at that spot at its next login.

## With Development reload

This section applies to a Source Checkout.

`lyracore dev watch` publishes the Module again with `clear=false`, so the Operator claim and the
spawn rows stay. Meld keeps working across a reload. A reload changes Module code, not spawns, so
Meld does not need to read the region again.

## What a save does

Save Spawns sends the region's edits as one `operator_apply_spawn_edits` call, which is one
transaction. A save has no undo. Meld keeps the edits it sent as JSON in `Meld/spawn-sql/` in your
user cache folder.

### Refusals, interruptions and limits

- **Refusal.** A Refusal rolls back the whole save, and Meld shows its message. Your edits stay in the
  editor. Correct the edit that the message names, or leave it out, and save again.
- **Realm not reachable.** If Meld cannot connect, it sends nothing and your edits stay in the editor.
  Check the connection and save again.
- **During a save.** Meld takes no spawn edits, undo or redo. After the save it reads the region
  again, keeps the edits you left out, and clears the undo steps for spawns.
- **Lost answer.** If the Realm's answer is lost, Meld reads the region again and lists the edits to
  check. It does not send them a second time. The region then shows what the Realm holds, so make an
  edit again if it is missing. If Meld cannot read the region, spawn edits and undo wait until you
  press Save Spawns again. That press only reads.
- **Patrols of new creatures.** A new creature's patrol goes in a second call. If that call fails,
  Meld says so and keeps the patrol for the next save.
- **Size limit.** A save over the call's limits (256 edits, 4,096 waypoints) is refused. Save fewer
  spawns at a time.

### Spawn identity, Instances, pools and groups

- Meld cannot change which creature a spawn is, because the spawn's guid holds the entry. Delete the
  spawn and place the other creature. The new spawn keeps nothing of the old one.
- A gameobject can be given another template and keeps its guid.
- On a dungeon or battleground map, the edits show in the next Instance. An Instance that is already
  running keeps its spawns.
- A region shows only the pooled gameobjects that their pools rolled. Saving one moves its pool member
  within its map, so later rolls stand at the new place. Moving one to another map or deleting one is
  refused, because the import owns the pool.
- Deleting a creature of an imported spawn group is refused.
- Any edit of a spawn that a Package placed is refused.
- Meld does not mark spawn-group or Package spawns before you save.

### Fields and values that are not saved, read-only or kept

- Fields that a spawn edit cannot carry are listed as not written: scale, equipment and pose, wander
  distance, formations and pools.
- A creature's equipment and spawn pools have no editor on a Realm.
- A new, brushed or pasted creature that moves at random wanders 6 yards. A pasted respawn range
  becomes its minimum. A new gameobject takes its template's respawn time. Meld lists each value that
  it did not write.
- A pasted spawn carries only its placement and patrol, and Meld says so after the paste. It gets no
  pose, mount, auras, starting health, event link, formation or pool from the spawn you copied.
- A new creature cannot use cyclic movement. A pasted cyclic creature gets waypoint movement if it has a
  patrol, and otherwise stands idle. The save message says which.
- Meld shows 0 for the wander distance of a creature that is already on the Realm. The Realm keeps the
  stored distance.
- A gameobject's respawn time and a creature's respawn range are read-only. A creature with one fixed
  respawn time can be changed.
- An edited patrol keeps the wait, facing, wander distance and script of the points you did not
  change.

## Item and creature saves

See [Item Refusals and limits](./operator-content-api.md#item-refusals-and-limits) and
[Creature templates](./operator-content-api.md#creature-templates) for the limits.

### Item saves

- An item save calls `operator_apply_item_edits` with the full template row. Players who wear the item
  get its new stats, and connected clients receive the new item query response.
- The creature editor's Shop tab saves the vendor offers through the same reducer, in its own call.

### Conditions

- The Shop tab edits each offer's condition.
- The Loot tab edits conditions on death, pickpocket and shared skinning lists.
- On either tab, enter an existing condition ID, or zero to clear it.
- Saving a shared skinning list affects every creature that uses it.
- Lists with equal-chance drops stay read-only, because replacing those rows would change their
  distribution.

### Creature saves

- A creature save calls `operator_apply_creature_edits` with the template and its display rows.
- The Spells tab saves the spell list through the same reducer, in its own call.
- After a creature save, the Realm respawns the open-world creatures of that entry, so they come back
  with the edit. Creatures in a running Instance, copies in a spawn group and Package spawns change
  when they are next created.
- A save that would respawn more than 2,000 creatures is refused.
- A spell list save respawns nothing.

### Creature spell lists

- A creature that uses an imported spell list shows it read-only.
- A creature with its own spells can be edited, up to eight spells. Clearing them brings an imported
  list back.
- A list of the creature's own that has custom priorities, conditions or a fallback cast can only be
  cleared.

### New and copied entries

New items and creatures get entries in the Operator Template Range. Meld has no delete for either.

Meld refuses to copy an item that has spell charges, such as a potion or scroll with a limited number
of uses. The copy would have unlimited uses.

A copied item does not take the following from the base item. After the copy, Meld lists those that the
base item had:

- damage school
- spell proc rates
- spell cooldown categories
- lock
- contained money
- required spell
- required honor rank
- duration
- extra flags
- wrapped gift

A copied creature keeps the base creature's looks, basic stats, money, spells and skinning list. It does
not take its death loot, pickpocket loot or shop. Mana, movement speeds, leash range and the flag for
calling guards use the Realm's defaults. Meld says so before and after the copy.

A new creature has no mechanic or school immunity, even one made from a boss, so it can be stunned.
An edit keeps a creature's own immunity. See
[creature templates](./operator-content-api.md#creature-templates).

### Fields Meld cannot save

Fields that Meld cannot save to a Realm are listed as not written. Meld's
[client notes](https://github.com/LyraCoreProject/Meld/blob/lyracore/LYRACORE.md) list them.

## Spell saves

For each save, the Spell Editor compiles the spell on the host with `lyracore-importer`, then calls
`operator_apply_spell_edits`. After the Realm accepts the save, the editor writes Spell.dbc and any
new icon and visual rows into `patch-4.MPQ`.

If the client patch fails, the Realm save stays committed. Save again to retry the patch. If this
failure happens while you are creating a spell, open the returned id and Save it instead of creating
another copy. A spell save does not change `patch-3.MPQ`.

### Spell compiler

In a Release, `lyracore editor` sets `MELD_LYRACORE_SPELL_COMPILER` to the importer that the Release
contains, unless you set the variable yourself.

In a Source Checkout, the `./lyracore` launcher supplies the variable, which names
`native-host/editor-spells.py`. A direct Meld launch must set this variable too. The script runs the
importer from this checkout with Cargo and builds it on first use. This does not change the pinned
`lyracore-cli`, whose `src/cmd/editor.rs` owns the editor command.

No token goes to the compiler. Meld continues to read the Owner Token from its token file and uses it
only for Realm requests.

### Spell source rows

The first read of a spell comes from the Operator's World Source, using the newest `spell_template`
row through build 5875. That is the world database that the last `lyracore import` fetched. Both a
Release and a Source Checkout find it through `.import/vmangos/current.json`. Without that database
the editor still starts, but you cannot edit spells. To select another local source, set
`MELD_LYRACORE_WORLD_SOURCE` to a SQLite path. Use the source that was imported into this Realm.

Later reads use `game_operator_spell_source` in the Realm, which commits with the compiled save. This
table retains server-only fields such as `customFlags`, bonus coefficients and script names.
Spell.dbc lacks these fields, and the compiled tables cannot reconstruct the source row. Changes made
outside this editor have no reconstructed source.

### Compilation

Meld extracts the range, duration, radius, cast-time and visual DBCs (`SpellRange`, `SpellDuration`,
`SpellRadius`, `SpellCastTimes` and `SpellVisual`) into a temporary directory in its user cache. It
takes them from its current client chain, including pending files and `patch-4`.

The importer reads that directory and the edited source rows, reuses the world import compiler, and
writes JSON on stdout. Diagnostics go to stderr. It touches no database.

In a Source Checkout, the standalone modes are:

```bash
native-host/editor-spells.py --read-spell-source 133
native-host/editor-spells.py --compile-spell-edits edits.json --dbc /path/to/extracted-dbc
```

Use `-` instead of `edits.json` to read from stdin. The input is an array of
`{ "create": false, "source": { "entry": "133", "build": "5875", ... }, "trainers": [...] }`:

- `source` must contain the full row with string values.
- `trainers` contains the existing full `game_trainer_spell` rows for that spell.

The compiler recalculates trainer offers in its curated trainer range and retains World Source
trainer offers, which belong to a separate Import Family. A derived trainer wrapper needs its taught
rank in the same compile batch.

### Imports and spell ids

- SQL spell import and export are unavailable on a Realm. The VMaNGOS spell path keeps its SQL save
  and reload behavior.
- Creature spell lists still use `operator_apply_creature_edits`.
- A spell import clears the stored editor source rows for the spell ids it replaces.
- New spells get ids in the Operator Spell Range, 60,000 through 65,535. A full spell import neither
  deletes those ids nor accepts them from a World Source. The range stays below 65,536 because the
  1.12 initial spellbook packet carries 16-bit spell ids.

## Restarts and imports

Saved edits survive a restart, because the Realm rebuilds its creatures from the edited rows.

The edits change the live database only. A new `lyracore import` has these effects:

| Content | After a new import |
| --- | --- |
| Edits to spawns, patrols, gameobjects, and imported creatures, items and spells | Removed |
| Items, creatures and spells made in the editor | Kept |
| Every creature spawn and every gameobject placement, including the ones you added | Deleted |

So an item, creature or spell made in the editor stays, but its placed spawns do not. A creature
copied from a base with an imported spell list also loses that list.

Until a new import, an edit stays in the Realm, where the Operator Content API saved it. The exception is
an edit to an imported spell, as the list below says. Nothing keeps an edit to a spawn, patrol,
gameobject, imported creature or imported item across a new import, except shop offers, death loot and
pickpocket loot that name an item made in the editor. Make the other edits again after the import
([durability](./operator-content-api.md#spawn-durability)).

A [Package](../packages/README.md) without Rust can carry only a spell edit:

- An import also removes a Package's changes to imported spells. Run `lyracore packages apply` after the
  import to apply them again.
- When `packages apply` applies spell changes, or runs with `--force-all`, it first loads all imported
  spells again. This removes World Editor edits to imported spells.

## Known gaps

- **Terrain.** On a Realm, Meld writes its terrain and client file edits to `patch-4.MPQ`, beside the
  `patch-3.MPQ` that `lyracore client sync` writes. The terrain import does not read patches above
  `patch-2.MPQ`, so terrain edits do not reach the Realm. Creatures keep walking on the old ground,
  and new water or buildings mean nothing to the Realm. Meld says so after a compile.
- **New maps.** A map made with File › New World cannot be published to a Realm.
- **Unsupported content.** These have no Realm support yet, and Meld says so before you start:
  gameobject templates and loot, quests, gossip and pages, zones, portals, flight paths, graveyards,
  transports, lifts, and accounts and characters.
- **Other databases.** On a Realm, Meld ignores a saved VMaNGOS folder and refuses an external
  database, so nothing you save there can reach another server.

## Change the pinned build

1. Push the Meld commit to the `lyracore` branch of
   [LyraCoreProject/Meld](https://github.com/LyraCoreProject/Meld).
2. Write its full SHA to `.lyracore-editor-rev`.

The next `lyracore editor` in a Source Checkout builds it, and so does the next Official Release
build. Upstream's changes come in by merging `Coldensjo/Meld`'s `main` into `lyracore`.
