# Terrain rollout

Run this checklist on a Realm that upgrades to terrain Geometry Generations, and for every later
terrain import. [Geometry Generations](../data-ingestion.md#geometry-generations) describes the
lifecycle and its costs.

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
   delete the rows with SQL in a maintenance window. The deep-water key holds the map in its top 32
   bits, so map `<m>`'s rows lie from `<m> * 4294967296` up to the next map's start:

   ```bash
   spacetime sql --server "$SPACETIME_SERVER" lyracore "DELETE FROM game_terrain_chunk WHERE map_id = <m>"
   spacetime sql --server "$SPACETIME_SERVER" lyracore "DELETE FROM game_terrain_deep_water WHERE key >= <m * 4294967296> AND key < <(m + 1) * 4294967296>"
   ```

   One SQL statement is one transaction, so a full continent's rows (about 650 MB) delete at once;
   import instead when the map is that large.

## Import

Set `CLIENT_DATA` to the client's `Data` directory and `SPACETIME_SERVER` to the Realm's loopback
HTTP URI. Use the Realm's World Import Profile.

1. Dry run. It reads the Shard and writes nothing. It prints, per map, the generation it would
   stage, its cells, append calls and bytes, the active generation it replaces, any discarded or
   abandoned staging generation, and the legacy rows it would delete.

   ```bash
   lyracore-importer --terrain "$CLIENT_DATA" --world-profile alliance-single \
     --server "$SPACETIME_SERVER" --db lyracore
   ```

2. Apply. Activation is one small transaction per map, and creatures replan their paths once, at
   activation. The import can run with the listeners open; the deletes that follow are bounded
   transactions: at most 6.3 MB for each discard call and about 10 MB for each legacy sweep call.

   ```bash
   lyracore-importer --terrain "$CLIENT_DATA" --world-profile alliance-single --apply \
     --server "$SPACETIME_SERVER" --db lyracore
   ```

3. Record each map's active generation: id, cells and source identity.

   ```bash
   spacetime sql --server "$SPACETIME_SERVER" lyracore "SELECT * FROM game_geometry_generation"
   ```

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
