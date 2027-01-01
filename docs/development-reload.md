# Development reload

`lyracore dev watch` hot-reloads Module code. When you save a Rust file, the running Realm gets the
new code while you are still in the game. There is no restart and no new login, and your character
stays where it stood. You can change a number, look at the result and change it again, as often as
you like.

`lyracore dev watch` needs a [Source Checkout](./quickstart-source.md). A project folder runs a
Release's prebuilt Module, so the command is refused there.

## Start it

```bash
lyracore dev watch
```

The first run builds the Native Host and a native development library.

1. Connect the client and log in. On a new Realm, first create an Account with
   `lyracore account create NAME` and [import the world](./importing-the-world.md). A Realm without
   an import has no creatures, objects or quests.
2. Edit Rust source in the Module or in a Package, and save.
3. The watcher builds the change, loads it into the running Realm and prints the build time, writer
   pause and total time.

Saves that arrive close together are combined. If you save during a build, the watcher discards that
build and starts again with the latest files.

### If a Realm is already running

If a Realm started by `dev up` is already running, stop it with `lyracore dev down` before you start
the watcher. This one-time switch ends the World Sessions that were open.

### Stop it

- Ctrl+C stops the watcher and leaves the Realm running.
- `lyracore dev down` stops the Realm. Accounts, Characters and items are kept. Living creatures
  start again at their spawn points, running fights end, and a dead creature keeps its respawn time.

## Hot reload

Each attach installs a whole Module. The watcher takes a copy of the sources, including enabled
Packages and local dependencies, and builds the rules library there. The Host checks the new
library and plans any migration while the game continues. Between calls it moves the live rows,
rebuilds their indexes and switches the rules. The engine keeps the saved rows in place.

Only the Operator on the local development Host can reload rules. The watcher sends the digest
of a staged library and checks which generation the Host installed. If the Host restarts or
another publish changes the rules, restart `lyracore dev watch` to attach to the new session.

### Changed function bodies

On Linux x86_64 and on macOS with Apple Silicon, the watcher replaces reducer bodies, methods and
ordinary functions of the Module and of Packages without a whole build. Elsewhere every edit builds
the whole Module.

Changed bodies can use `ReducerContext`, tables, private helpers and other Module code. You can add a
helper in the same file as its callers. Each save includes every changed body since the last
whole build. Reverting all of them clears the patch immediately.

If a replacement panics or returns an error from the reducer, the call rolls back and the
patch stays installed. With native rules, a `Home` also runs outside a reducer: at a commit, for SQL
and for a new subscription. If its replacement panics there, the Shard closes and opens again with the
patch. Fix the source and save again. A Host restart restores the last whole
Module. Starting watch again installs the current sources.

Edits to signatures, types, constants or generic functions build the whole Module.
The watcher prints the reason for each whole build. Use `lyracore dev watch --whole` to build
the original files on every change. The faster mode opens private items in the development
copy so a patch can name them. Regular builds still check privacy.

## What it reloads

### Code

The watcher reloads any change to reducer bodies and the functions they call.

Code that runs when the Host opens the Realm, such as `module/src/shard_start.rs` and the placement
of creatures, is loaded but does not run on a reload. To see it run, use the commands under
[Refused changes](#refused-changes): `dev up` publishes the code, and the next start runs it.

### Additions the Native Host does not use

A reload can add a table, an index, a reducer or a column with a default. Keep the signatures
of existing reducers. The Host also checks whether a subscription or timer still needs the old
table layout.

When a table changes, the watcher then runs `debug_repair_after_publish`, as `dev up` does, to seed
the new table and arm its schedule. An edit to seed data or to a schedule's interval changes no
table, so the reload does not apply it.

The repair runs again when you stop the Realm with `lyracore dev down` and start
`lyracore dev watch`. It adds missing rows and rearms some schedules. Most existing seed rows and
some intervals keep their old values.

## What it will not reload

| Change | What happens and what to do |
| --- | --- |
| A build that fails | The current Module keeps running. Fix the source and save again. |
| The arguments of a reducer the Host calls, or a table it reads | The Host refuses the reload. See [Host layouts](#host-layouts). |
| A Volatile Table that is not listed | The Host refuses the reload and names the table. See [Unlisted Volatile Tables](#unlisted-volatile-tables). |
| A change that would end SpacetimeDB client connections, such as a removed table, or one SpacetimeDB cannot migrate at all | The Host refuses it. |
| A change to the Native Host | The watcher only publishes the Module. Stop the Realm with `lyracore dev down` and start `lyracore dev watch` again. |

After a refusal, the previous Module keeps running and the watcher waits for the next save.

A change that reloads keeps the same client connection. It can still change gameplay or contain a
bug, so this workflow does not replace `lyracore preflight` or the tests a pull request needs.

### Host layouts

The reducers the Host calls are the ones named `native_…`. The tables it reads are the ones whose
accessor is named `game_native_…`, stored as `volatile_game_native_…` when they are volatile.

The Host was compiled against their layouts. It therefore refuses a reload that changes one of those
layouts, or that adds or removes a `native_…` reducer or a `game_native_…` table. You can edit the
body of such a reducer.

### Unlisted Volatile Tables

A table stored as `volatile_…` must be in `VOLATILE` in `module/src/restart_tables.rs`, or the Host
refuses the reload and names the table. A new Volatile Table starts empty, and its Shard Start code
runs when the Host next opens the Realm. See [Volatile Tables](./danger-zones.md#volatile-tables).

## Refused changes

Stop the watcher with Ctrl+C, then run:

```bash
lyracore dev down
lyracore dev up
lyracore dev down
lyracore dev watch
```

`dev up` starts the rebuilt Host and publishes through the usual migration checks. If those checks
refuse the change, resolve the migration before you return to the watcher. This sequence ends the
open World Sessions.

## Changes that need no Module edit

`lyracore packages config NAME KEY VALUE` changes a value that a Package exposes as Package Config.
It writes one row through the running Module. A Rust constant still needs a code edit.

`lyracore packages apply` is a separate workflow from the watcher. It:

- builds Package artifacts that are missing or stale
- applies spell Package Deltas and Runtime Scripts
- builds and publishes the Module when an installed Package has Rust source or a Package Teardown is
  pending

`lyracore packages watch` applies spell Package Deltas and Runtime Scripts again after each save. It never
publishes, so players stay online. It also works with a Release.

## Disk use

### Build caches

The build cache is in `.lyracore/dev-reload-target/`, and the frozen source copy is in
`.lyracore/dev-native-source/`. Keep both between edits.

The cache takes about 11 GB, most of it the compiler's own record of the last builds. A change of
dependencies starts a second record of about 8 GB and leaves the first one. To free the space, stop
the watcher and delete `.lyracore/dev-reload-target/`. The next start compiles everything again.

### Realm data

The Host records a reference to the installed library in the database. Keep `.lyracore/rules/` with the
Realm data: without that library, the Realm stays closed until the next publish. The CLI keeps the library
that the Realm runs and the one before it. A later publish or reload deletes other libraries that are older
than ten minutes. The Host keeps old libraries mapped until it exits.

As in every Realm, the Native Host keeps the two newest valid snapshots to recover from, and removes
older history. Accounts, Characters, items and the installed Module stay in what it keeps.

This is not a fixed disk quota. Large transactions, snapshot work and cleanup errors can leave more
on disk. The Host logs a cleanup failure and keeps the recovery files. Do not delete individual
commit-log files from `.lyracore/native-data/` of a Realm you intend to keep. The
[disk policy](./operations/disk-policy.md#history-pruner) gives the retention rules.

Before you change the SpacetimeDB pin, test recovery with the new Host on a disposable copy of the
stopped Realm's data directory.
