# Vmap rollout

Run this checklist when a native Realm first gets exact collision geometry (vmap), or imports a new
generation. It is a maintenance operation with a human approval gate. Keep `game_config.vmap_enabled`
false while importing and checking. A successful import is data, not permission to change gameplay.

New Realms start with checks off and `vmap_enable_on_first_approval` set. Existing Realms
keep their stored setting and a missing row still disables checks. Before the first import or a replacement, record the current setting,
turn it off with `set_vmap_enabled false` during maintenance and verify it is off before
applying geometry. Leave it off through the probes and approval below.

On a Release, the first `lyracore import` into a fresh Realm does this rollout without the probes: once
it has verified the world, it approves the geometry and turns the checks on. `vmap_enabled` is then
true, and that Realm does not need this page. To probe the geometry before the checks turn on, import
with `--no-vmap-approval` and start at step 2 of [Import](#import).

## Before you start

- The Realm has one Shard, `lyracore`. It holds terrain and nav chunks for maps 0 and 1 and has
  `game_config.hosts_instances` true (the default). The importer refuses a map the Shard does not
  own.
- Set `CLIENT_DATA` to the approved 1.12.1 client's `Data` directory, and `SPACETIME_SERVER` to the
  Realm's loopback HTTP URI. `importer/manifests/world-profiles.json` owns the canonical profiles, so
  do not copy their rectangles here.
- Set `WORLD_PROFILE` to the Realm's World Import Profile: `full-world`, unless its world was imported
  with another `--world-profile`. A smaller profile replaces the collision of its maps with less than
  the Realm needs. `alliance-single` covers both continent corridors and the
  `deadmines-entry-exit` Instance Vmap Slice (Map 36, cells x 511 to 513 and y 522 to 524). The slice
  supplies no terrain, Navigation Coverage or collision for the rest of Deadmines.
- Run `lyracore sql` in the project folder or the Source Checkout. On a Release, `spacetime` is not
  on your PATH, and `lyracore-importer` is in the Release's `libexec/` folder.
  [Printed commands](#printed-commands) has the form to use for both, here and in the importer's
  messages.
- Record the module and importer commit, the client-data identity, the maintenance window, the
  operator and the importer output.

## Printed commands

This page and the importer give the short form of `spacetime` and `lyracore-importer` commands. Both
need the Realm's Operator token, which is in `.lyracore/native-cli.toml` in the project folder.

On a Release, set `RELEASE` to the folder that holds its `release.json`. Then run the commands in the
project folder in this form:

```bash
"$RELEASE/libexec/spacetime" --config-path .lyracore/native-cli.toml \
  call --server "$SPACETIME_SERVER" lyracore -- discard_vmap_generation <id>

LYRACORE_SPACETIME_CONFIG_PATH=.lyracore/native-cli.toml "$RELEASE/libexec/lyracore-importer" \
  --vmap-prepare-coverage <new id> --apply --server "$SPACETIME_SERVER" --db lyracore
```

In a Source Checkout, add the same `--config-path` and `LYRACORE_SPACETIME_CONFIG_PATH` to your own
`spacetime` and `lyracore-importer`.

## Import

1. Publish the Module from the same checkout first. Dry run, then apply. A retry with the same importer
   version, client data and profile resumes the same generation and adds no duplicate chunk rows. Any
   other run makes a new generation and names each [unfinished one](#unfinished-generations). `--apply` deletes every discarded generation of each
   map it imports, before and after it activates the new one, and so also deletes the map's active
   generation once a new one replaces it. The dry run lists those generations, the active one that
   will be replaced, and their chunk bytes, and deletes nothing. The first `--apply` after an
   upgrade, on a Shard that re-imported a map several times, deletes all of that map's superseded
   generations inline ([superseded generations](#superseded-generations)).

   ```bash
   lyracore-importer --vmap "$CLIENT_DATA" --world-profile "$WORLD_PROFILE" \
     --server "$SPACETIME_SERVER" --db lyracore
   lyracore-importer --vmap "$CLIENT_DATA" --world-profile "$WORLD_PROFILE" --apply \
     --server "$SPACETIME_SERVER" --db lyracore
   ```

   The Map 36 dry run records the Map.dbc, WDT, the two ADTs, WMO roots and WMO groups, and every
   route sample. It stops if a selected WMO group references an active doodad. Resolve that
   format support against the same archive before applying. Do not drop the doodad or substitute a
   flat floor. Any remaining static geometry finding blocks `--apply`.
2. Record each map's active generation: profile, id, source and selection identity, chunk count,
   bytes and digest. With `alliance-single`, the Map 36 selection must name `deadmines-entry-exit` and the 3 by 3 collar.

   ```bash
   lyracore-importer --vmap-status --map 0 --server "$SPACETIME_SERVER" --db lyracore
   lyracore-importer --vmap-status --map 1 --server "$SPACETIME_SERVER" --db lyracore
   lyracore-importer --vmap-status --map 36 --server "$SPACETIME_SERVER" --db lyracore
   ```
3. Confirm the Gate is off. A missing config row counts as false. Record that and insert nothing.

   ```bash
   lyracore sql "SELECT vmap_enabled FROM game_config WHERE id = 0"
   ```

## Probe

`debug_vmap_ray`, `debug_floor_probe` and `debug_vmap_area_info` read active geometry and do not
need `vmap_enabled`. Do not use `set_vmap_enabled true` as a shortcut. It enables the behavior
under acceptance.

- Pick a ray that crosses a WMO wall and a point on an elevated model floor above different
  terrain. Keep the coordinates and log excerpts. The ray must report a WMO hit (`los` and
  `collision`), and the floor probe must pick the model `floor_z` over terrain. Repeat on map 1.
- Probe the indoor answer that the land-mount refusal and indoor dismount read. An interior point
  must report a group id with `indoor` true, and a nearby open-world point must report none.

  ```bash
  spacetime call --server "$SPACETIME_SERVER" lyracore -- debug_vmap_ray 0 <x0> <y0> <z0> <x1> <y1> <z1>
  spacetime call --server "$SPACETIME_SERVER" lyracore -- debug_floor_probe 0 <x> <y> <probe_z>
  spacetime call --server "$SPACETIME_SERVER" lyracore -- debug_vmap_area_info 0 <x> <y> <z>
  ```

  A generation verified before `game_vmap_indoor_cell` existed has no marker rows and answers
  `indoor` false everywhere ([schema](../schema.md#game_vmap_indoor_cell-modulesrcvmaprs)). Run
  `verify_vmap_generation` on it again, or import again, before you record indoor evidence.

## Instance doors

DOOR and BUTTON models join sight and collision rays once `vmap_enabled` is on. They live in
`game_go_collider` rows per map and instance, layered over the static generation. Imports, pool
activation, debug spawns and instance creation register eligible doors. `rebuild_go_colliders`
reconciles existing rows after a publish. Collision scale and triangles come from `game_go_model`, so
a Package that changes a template's size or display needs a matching model artifact.

Before imported Deadmines acceptance, import the approved DOOR and BUTTON models, run
`rebuild_go_colliders`, then use `debug_vmap_ray_instance` with the instance id as its last argument
(`debug_vmap_ray` probes instance 0). Record the Factory Door hit while closed, the clear ray after
`debug_encounter_open_door`, and a closed sibling instance. Retain `debug_bench_collision_gate` and
`debug_bench_los` results on the imported canonical box.

## Enable

1. A human reviewer approves the generation and probe evidence and the maintenance window. Capture
   the approval, command, time and prior value of `vmap_enabled`.
   On a new Realm the Operator submits the reviewed active generation IDs for all maps in one
   call. Replace the example IDs with those recorded above.

   ```bash
   spacetime call --server "$SPACETIME_SERVER" lyracore -- approve_initial_vmap_import '[7001,7002,7003]'
   ```

   This enables checks once and clears `vmap_enable_on_first_approval`. Pending imports,
   an empty set or a changed generation list prevent approval. On existing Realms and subsequent
   imports, restore the recorded setting with `set_vmap_enabled` after approval.
2. With a disposable 1.12.1 client Character, check collision at the chosen wall and elevated
   floor, then normal movement and line of sight nearby. Record Character, map, coordinates, client
   build, expected and observed result, and the log window.
3. If any result is ambiguous, set the Gate off, keep the active generation for diagnosis and mark the
   rollout inconclusive. The import already deleted the prior generation. It could never be
   activated again (activation needs a verified generation), so only SQL diagnosis of its rows is
   lost. To go back to it, import its client data again.

## Superseded generations

Nothing reads a discarded generation: every collision, indoor and Navigation Coverage query
resolves the map's active generation first, and no reducer moves a discarded generation back. Its
chunks, receipts, indoor cells and coverage rows are dead weight in the tables and snapshots.

Two reducers delete them, whole cells at a time, until a call has deleted about 4 MB of chunk and
coverage rows. The writes of one call stay bounded at any map size. Each call also reads every
remaining receipt row of the generation (about 28 bytes each), so that read grows with the
generation and shrinks as removal proceeds. Repeat a call until the `game_vmap_generation` row is
gone: a call whose batch ends exactly at the last row leaves the generation row for the next call. A
call for an id that no longer exists does nothing.

- `remove_discarded_vmap_generation <id>` deletes only a generation already in state 3 and refuses
  any other. The importer uses it, so it never deletes a generation another import staged again.
- `discard_vmap_generation <id>` first marks a staging or verified generation discarded. It
  refuses the active generation. Use it by hand for an abandoned import.

A Shard imported before this removal existed keeps every superseded generation of each map it
re-imported. An import interrupted while staging or verifying, followed by an import of other
content, leaves an abandoned generation in state 0 or 1 that nothing reads and the importer does
not delete. Find both, with the chunk bytes each holds:

```bash
lyracore sql "SELECT id, map_id, state, expected_bytes FROM game_vmap_generation WHERE state <> 2"
```

A state 0 row, or briefly a state 1 row between verify and activate, can also be an import running
now; leave it until that import ends. Clear a row with about `expected_bytes / 4 MB + 1` calls,
querying again until its id is gone. An `--apply` import of the map clears its state 3 rows too.
Publish deletes nothing.

```bash
spacetime call --server "$SPACETIME_SERVER" lyracore -- discard_vmap_generation <id>
```

Deleting rows does not shrink history already written: older snapshots and commit-log segments keep
the rows until the [history pruner](./disk-policy.md#history-pruner) deletes them.

## Unfinished generations

An import that stops early leaves its generation staging (state 0) or verified (state 1). While one
exists, `approve_initial_vmap_import` and `set_vmap_enabled true` refuse with "finish or discard pending
vmap imports". Run the same import again to finish it. This does not work after an update that changes
the chunk format, such as the one from 0.1.0: the same client data then gives another id.

The dry run and the end of an `--apply` name each unfinished generation of the imported maps that is not
their own, with the command that discards it. The importer discards none itself, because it can belong to
an import that is still running. Once no import of that map runs, use the command in its
[full form](#printed-commands). One call lifts
the refusal; the next import of the map deletes the rows that are left.

```bash
spacetime call --server "$SPACETIME_SERVER" lyracore -- discard_vmap_generation <id>
```

## Chunk formats

The importer writes each chunk in the shared corners format, which needs much less memory than the
format of the 0.1.0 importer ([schema](../schema.md#game_vmap_generation_chunk-modulesrcvmaprs)). The
Module reads both, so a Realm that keeps its old rows works as before. It gains the memory only after
a new vmap import, which makes a new generation with a new id for each map.

That import deletes the old generation with its Navigation Coverage. `nav_coverage_enabled` stays on, but
walkability on the map then reads navigation without coverage. The importer prints this command for each
such map, after the map and again at the end, also when a later map fails. Run it in its
[full form](#printed-commands) when the import has finished:

```bash
lyracore-importer --vmap-prepare-coverage <new id> --apply --server "$SPACETIME_SERVER" --db lyracore
```

The 0.1.0 Module cannot read the new format. It refuses the first append of such an import, and the
importer then tells you to publish the matching Module. A Realm that goes back to
0.1.0 with new rows has no static collision until its geometry is imported again with the 0.1.0 importer.

### Query time

This compares one line of sight query over a synthetic building in both formats. It needs no Realm:

```bash
cargo test --release -p lyracore-shared collision_query_time -- --ignored --nocapture
```

This packs the whole stock world from a client, checks that both formats give the same triangles, and
prints their size and decode time. It writes no Realm. The spool needs a few GB under `TMPDIR`:

```bash
LYRACORE_CLIENT_DATA="$CLIENT_DATA" cargo test --release -p lyracore-importer \
  --bin lyracore-importer stock_collision_formats -- --ignored --nocapture
```

On a Realm, `debug_bench_los` with `exact` true times the same queries in the Module. Run it before and
after the new import.

## Movement height checks

The Flight and Under-world movement violations (kinds 5 and 6 in `game_movement_violation`) cast a
collision ray. Nobody has measured that cost on a busy Realm, so the Gate
`game_config.movement_height_checks_enabled` keeps them off. They also need `vmap_enabled` and
collision rows for the Character's cell. The fall and gravity-flag violations do not need this Gate.

1. With `vmap_enabled` on, record reducer time for movement on a normal load.
2. Turn the Gate on and record the same measurement. Then play a normal session (jumps, long falls,
   stairs, swimming, a city on a model floor, bridges, an elevator, Charge) and confirm that
   `SELECT * FROM game_movement_violation` stays empty. The rows are reaped after a second, so query
   during the session.

   ```bash
   spacetime call --server "$SPACETIME_SERVER" lyracore -- debug_set_movement_height_checks_enabled true
   ```
3. If the cost rises too much or a normal session gives a row, set the Gate off again.
