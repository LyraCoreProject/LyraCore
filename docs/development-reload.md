# Development reload

`lyracore dev watch` rebuilds Module code when you save and publishes it to the running Realm. The
client stays connected.

## Start it

```bash
lyracore dev watch
```

The first run builds the Native Host and the development WASM. Then:

1. Connect the client and log in.
2. Edit Rust source in the Module or in a Package, and save.
3. The watcher rebuilds the WASM, publishes it and prints the build and publish times.

Saves that arrive close together are combined. A save during a build starts another build when
the first finishes.

If a Realm started by `dev up` is already running, stop it first with `lyracore dev down`. That
one switch ends the World Sessions that were open. Ctrl+C stops the watcher and leaves the Realm
running. `lyracore dev down` stops the Realm and keeps its data.

## What it will not reload

- **A build that fails.** The current Module keeps running. Fix the source and save again.
- **A change to the Module definition.** That includes a table, private tables too, and a
  reducer's arguments. The Host refuses it. Use the sequence below.
- **A change to the Native Host.** The watcher only publishes the Module. Stop the Realm with
  `lyracore dev down` and start `lyracore dev watch` again.

A change that reloads keeps the same client connection. It can still change gameplay or contain a
bug, so this workflow does not replace `lyracore preflight` or the tests a pull request needs.

## Schema changes

For a schema change that SpacetimeDB can migrate automatically, stop the watcher with Ctrl+C,
then:

```bash
lyracore dev down
lyracore dev up
lyracore dev down
lyracore dev watch
```

`dev up` publishes through the usual migration checks. If they refuse the change, resolve the
migration before you return to the watcher. This sequence ends the open World Sessions. A Package
change that alters the Module definition needs the same steps.

## Changes that need no build

- `lyracore packages config NAME KEY VALUE` changes a value a Package exposes as Package Config.
  It writes one row through the running Module.
- `lyracore packages apply` applies Package Deltas and Runtime Scripts. It can also publish Rust
  Packages, and it is a separate workflow from the watcher.

A Rust constant still needs a code edit.

## Disk use

The build cache is in `.lyracore/dev-reload-target/`. Keep it between edits.

Each reload writes the old and the new WASM to the local commit log. With the current 33 MB
development artifact that is about 66 MB a reload. While the watcher runs, the Native Host keeps
two verified snapshots to recover from and removes older history. Accounts, Characters, items and
the installed Module stay in what it keeps.

This is not a fixed disk quota. Large transactions, snapshot work and cleanup errors can leave
more on disk, and the Host logs a cleanup failure and keeps the recovery files. Do not delete
individual commit-log files from `.lyracore/native-data/` of a Realm you intend to keep.
[The architecture](./architecture.md#development-reload) gives the retention rules.

Before you change the SpacetimeDB pin, test recovery with the new Host on a disposable copy of
the stopped Realm's data directory.
