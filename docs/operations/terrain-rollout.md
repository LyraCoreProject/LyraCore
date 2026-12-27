# Terrain and navigation rollout

Run this checklist on a Realm that upgrades to terrain or navigation Geometry Generations, and for
every later terrain or navigation import. [Geometry Generations](../data-ingestion.md#geometry-generations)
describes the lifecycle and its costs. [Navigation](#navigation) lists what differs for
navigation. The commands need the Realm's Operator token, in the form that
[Printed commands](./vmap-rollout.md#printed-commands) shows.

## Upgrade

A Shard imported before this release keeps its terrain in `game_terrain_chunk` and
`game_terrain_deep_water`. Readers keep using those rows until a terrain import activates a
generation for the map, so the publish does not change terrain under running Characters.

1. Publish the Module and call `debug_repair_after_publish`, as after every publish
   ([danger zones](../danger-zones.md#after-every-publish)). The publish adds two tables and no
   column, so it disconnects no client. Nothing in the repair touches terrain.
2. Open the listeners when the rest of the release allows. Terrain stays as it was.
3. In a maintenance window, reimport terrain with the importer from the same checkout (below). Each
   map's import activates its generation, then deletes that map's legacy rows.
4. Confirm that the legacy tables are empty. The release that deletes their declarations aborts its
   publish on a Shard where they are not ([legacy terrain](../danger-zones.md#legacy-terrain)).

   ```bash
   spacetime sql --server "$SPACETIME_SERVER" lyracore "SELECT COUNT(*) AS n FROM game_terrain_chunk"
   spacetime sql --server "$SPACETIME_SERVER" lyracore "SELECT COUNT(*) AS n FROM game_terrain_deep_water"
   ```

   When a count is not 0, list the maps that still hold legacy rows:

   ```bash
   spacetime sql --server "$SPACETIME_SERVER" lyracore "SELECT map_id FROM game_terrain_chunk" | sort -u
   ```

   Import terrain for each map the Realm's profile names. A map the profile no longer names keeps
   its rows, and `remove_legacy_terrain` refuses it, because readers still use them. Either import
   that map's terrain with a profile that names it, or, when the Realm needs no terrain there,
   delete the rows with SQL in a maintenance window. The import replaces every map its profile
   names, so do not use one that covers another map of the Realm less fully. The deep-water key
   holds the map in its top 32 bits, so map `<m>`'s rows lie from `<m> * 4294967296` up to the next
   map's start:

   ```bash
   spacetime sql --server "$SPACETIME_SERVER" lyracore "DELETE FROM game_terrain_chunk WHERE map_id = <m>"
   spacetime sql --server "$SPACETIME_SERVER" lyracore "DELETE FROM game_terrain_deep_water WHERE key >= <m * 4294967296> AND key < <(m + 1) * 4294967296>"
   ```

   One SQL statement is one transaction, so a full continent's rows (about 650 MB) delete at once;
   import instead when the map is that large.

## Import

Set `CLIENT_DATA` to the client's `Data` directory and `SPACETIME_SERVER` to the Realm's loopback
HTTP URI. Set `WORLD_PROFILE` to the Realm's World Import Profile: `full-world`, unless its world
was imported with another `--world-profile`. The import replaces the whole generation of each map
the profile names, so a smaller profile leaves its maps with less terrain or navigation than the
Realm needs. The dry run prints the cells of the new generation and of the one it replaces: compare
them before you apply.

1. Dry run. It reads the Shard and writes nothing. It prints, per map, the generation it would
   stage, its cells, append calls and bytes, the active generation it replaces, any discarded or
   abandoned staging generation, and the legacy rows it would delete.

   ```bash
   lyracore-importer --terrain "$CLIENT_DATA" --world-profile "$WORLD_PROFILE" \
     --server "$SPACETIME_SERVER" --db lyracore
   ```

2. Apply. Activation is one small transaction per map. Each activation halts, once, every unit
   walking a planned path anywhere on the Shard, and a scripted move stays halted
   ([what activation does](../data-ingestion.md#what-activation-does-to-movement)): import with
   play stopped when quest scripts may be running. On a map with vmap Navigation Coverage, the
   import then derives the coverage again from the new heights
   ([Navigation Coverage](../data-ingestion.md#navigation-coverage)); walkability reads navigation
   without coverage until it finishes. Do not run `--vmap-prepare-coverage` for the map while the
   terrain import runs. The deletes that follow are bounded transactions: at most
   6.3 MB for each discard call and about 10 MB for each legacy sweep call.

   ```bash
   lyracore-importer --terrain "$CLIENT_DATA" --world-profile "$WORLD_PROFILE" --apply \
     --server "$SPACETIME_SERVER" --db lyracore
   ```

3. Record each map's active generation: id, cells and source identity.

   ```bash
   spacetime sql --server "$SPACETIME_SERVER" lyracore "SELECT * FROM game_geometry_generation"
   ```

## Navigation

Navigation follows the same steps with `--nav` in place of `--terrain`. A Shard imported before
navigation generations keeps its navigation in `game_nav_chunk`, and readers keep using it until a
navigation import activates a generation for the map; the publish adds `game_navigation_cell` and
no column, so it disconnects no client.

```bash
lyracore-importer --nav "$CLIENT_DATA" --world-profile "$WORLD_PROFILE" \
  --server "$SPACETIME_SERVER" --db lyracore
lyracore-importer --nav "$CLIENT_DATA" --world-profile "$WORLD_PROFILE" --apply \
  --server "$SPACETIME_SERVER" --db lyracore
```

- The activation of each map stops, once, every creature, Character and bot walking a planned
  path anywhere on the Shard, where it is drawn or at its stored point; a profile with N maps does
  it N times, and so does each terrain activation. A scripted move with pathfinding stays halted
  until its script moves it again
  ([what activation does](../data-ingestion.md#what-activation-does-to-movement)). Import with
  play stopped when the Realm is busy or quest scripts may be running.
- After activation the import deletes the replaced generation in calls of at most about 10.3 MB,
  then the map's `game_nav_chunk` rows in 256 calls of 4 columns, at most about 6.4 MB each.
- To confirm the legacy table is empty, and to list the maps left:

  ```bash
  spacetime sql --server "$SPACETIME_SERVER" lyracore "SELECT COUNT(*) AS n FROM game_nav_chunk"
  spacetime sql --server "$SPACETIME_SERVER" lyracore "SELECT map_id FROM game_nav_chunk" | sort -u
  ```

  For a map the profile no longer names, import its navigation with a profile that names it and
  covers no other map of the Realm less fully, or, when the Realm needs no navigation there, delete
  its rows in a maintenance window: `DELETE FROM game_nav_chunk WHERE map_id = <m>`. One SQL
  statement is one transaction, so a continent's legacy navigation (roughly 100 MB or more) deletes
  at once; import instead when the map is that large.
- A navigation activation leaves Navigation Coverage as it is: coverage reads no navigation row.
  A terrain activation marks it stale and the terrain import derives it again
  ([Navigation Coverage](../data-ingestion.md#navigation-coverage)).

## After a failure

A run that fails before activation leaves the map's active generation in use and a staging
generation beside it. Run the same import again: it derives the same generation id from the same
rows, skips the cells already stored and activates. A run against different client data or another
profile stages a different generation and prints each staging generation it did not stage, with
its cells and size: a full map's can hold about 650 MB. Nothing deletes one on its own, because it
can belong to an import that is still running. Once no import of that map runs, delete it; the dry
run prints what it would delete:

```bash
lyracore-importer --discard-generation <id> --server "$SPACETIME_SERVER" --db lyracore
lyracore-importer --discard-generation <id> --apply --server "$SPACETIME_SERVER" --db lyracore
```

It refuses the active generation, and repeats `discard_geometry_generation` until the generation
row is gone. To list every generation that is not active (state 1), with its size:

```bash
spacetime sql --server "$SPACETIME_SERVER" lyracore "SELECT id, map_id, state, stored_cells FROM game_geometry_generation WHERE state <> 1"
```

A run that fails after activation leaves the replaced generation discarded or the map's legacy
rows in place. Nothing reads either. The next import of the map deletes them, or
`--discard-generation <id> --apply` deletes the discarded generation.

Deleting rows does not shrink history already written: older snapshots and commit-log segments keep
the rows until the [history pruner](./disk-policy.md#history-pruner) deletes them.
