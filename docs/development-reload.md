# Development reload

`lyracore dev watch` hot-reloads Module code. Save a Rust file and the running Realm has the new
code while you are still in the game: no restart, no login, and your character stays where it
stood. You can change a number, look at the result, and change it again, as often as you like.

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

## Hot reload

Most edits change what functions do: a formula, a condition, a new branch. The watcher builds
only the functions you changed, and the Native Host loads them into the Module it runs. No Module
is installed and nothing is written to the database, so the change is there when you look back at
the game. The watcher prints `Building N changed function(s)...`, and then the time the reload
took on your machine.

A new helper function is part of the same reload when only changed functions of the same file
call it. A mistake in a changed body comes back as a compiler error just as quickly, and the
Realm keeps the code it had.

An edit that changes more than function bodies, such as a signature, a new type or a new method,
builds and publishes the whole Module. That takes longer, and the client still stays connected.
The watcher names the reason. A change inside a generic function, a `const` or `async` function
and a function with an attribute such as `#[inline]` also build whole.
[The command reference](https://github.com/LyraCoreProject/lyracore-cli/blob/main/docs/commands.md#patched-functions)
has the full list.

The patched functions are in the Host's memory, and the Module in the database is the last whole
build. The watcher publishes a whole build of your source when it starts. A Host that restarts
while the watcher runs is back on the last whole build until your next save.

To patch functions, the watcher builds from a copy of the Module source in which every item is
public. That build does not report a use of a private item from another module; `lyracore
preflight`, the tests and CI do. `lyracore dev watch --whole` builds your own files as one crate
on every edit, as the watcher did before.

If a Realm started by `dev up` is already running, stop it first with `lyracore dev down`. That
one switch ends the World Sessions that were open. Ctrl+C stops the watcher and leaves the Realm
running. `lyracore dev down` stops the Realm and keeps its data.

## What it reloads

- **Code.** Any change to reducer bodies and the functions they call.
- **Additions the Native Host does not use.** A reload can add a table, an index or a reducer, and
  can change or remove a reducer. When a table changes, the watcher then runs
  `debug_repair_after_publish`, as `dev up` does, to seed the new table and arm its schedule. An
  edit to seed data or to a schedule's interval changes no table, so it takes effect at the next
  `dev up`.

## What it will not reload

- **A build that fails.** The current Module keeps running. Fix the source and save again.
- **A reducer the Host calls or a table it reads.** These are the reducers named `native_…` and
  the tables named `game_native_…`. The Host was compiled against their layouts, so it refuses a
  reload that changes one.
- **A change that would end SpacetimeDB client connections,** such as a removed table or a new
  column, or one SpacetimeDB cannot migrate at all. The Host refuses it.
- **A change to the Native Host.** The watcher only publishes the Module. Stop the Realm with
  `lyracore dev down` and start `lyracore dev watch` again.

After a refusal the previous Module keeps running and the watcher waits for the next save.

A change that reloads keeps the same client connection. It can still change gameplay or contain a
bug, so this workflow does not replace `lyracore preflight` or the tests a pull request needs.

## Refused changes

Stop the watcher with Ctrl+C, then:

```bash
lyracore dev down
lyracore dev up
lyracore dev down
lyracore dev watch
```

`dev up` starts the rebuilt Host and publishes through the usual migration checks. If they refuse
the change, resolve the migration before you return to the watcher. This sequence ends the open
World Sessions.

## Changes that need no build

- `lyracore packages config NAME KEY VALUE` changes a value a Package exposes as Package Config.
  It writes one row through the running Module.
- `lyracore packages apply` applies Package Deltas and Runtime Scripts. It can also publish Rust
  Packages, and it is a separate workflow from the watcher.

A Rust constant still needs a code edit.

## Disk use

The build cache is in `.lyracore/dev-reload-target/`, and the public copy of the Module source in
`.lyracore/dev-reload-source/`. Keep both between edits.

A reload of function bodies writes nothing to the Realm's data. A whole reload writes the old
and the new WASM to the local commit log, about 68 MB with the current 34 MB development
artifact. While the watcher runs, the Native Host keeps
two verified snapshots to recover from and removes older history. Accounts, Characters, items and
the installed Module stay in what it keeps.

This is not a fixed disk quota. Large transactions, snapshot work and cleanup errors can leave
more on disk, and the Host logs a cleanup failure and keeps the recovery files. Do not delete
individual commit-log files from `.lyracore/native-data/` of a Realm you intend to keep.
[The architecture](./architecture.md#development-reload) gives the retention rules.

Before you change the SpacetimeDB pin, test recovery with the new Host on a disposable copy of
the stopped Realm's data directory.
