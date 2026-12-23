# Development reload

`lyracore dev watch` hot-reloads Module code. Save a Rust file and the running Realm has the new
code while you are still in the game: no restart, no login, and your character stays where it
stood. You can change a number, look at the result, and change it again, as often as you like.

`lyracore dev watch` needs a [Source Checkout](./quickstart-source.md). A project folder runs a
Release's prebuilt Module, and the command is refused there.

## Start it

```bash
lyracore dev watch
```

The first run builds the Native Host and the development WASM. Then:

1. Connect the client and log in. On a new Realm, first create an Account with
   `lyracore account create NAME` and [import the world](./importing-the-world.md). A Realm without an
   import has no creatures, objects or quests.
2. Edit Rust source in the Module or in a Package, and save.
3. The watcher builds the change, loads it into the running Realm and prints the build and publish
   times.

Saves that arrive close together are combined. A save during a build starts another build when
the first finishes.

## Hot reload

Most edits change what functions do: a formula, a condition, a new branch. For an edit under
`module/src`, the watcher builds only the functions you changed, and the Native Host loads them into
the Module it runs. No Module is installed and nothing is written to the database, so the change is
there when you look back at the game. The watcher prints `Building N changed function(s)...`, and then the time the reload
took on your machine. An edit in a Package always builds the whole Module.

A new helper function is part of the same reload when only changed functions of the same file
call it. A type error in a changed body comes back as a compiler error just as quickly, and the
Realm keeps the code it had. A name that the compiler cannot find starts a whole build before the
error is final.

An edit that changes more than function bodies, such as a signature, a new type or a new method,
builds and publishes the whole Module. That takes longer, and the client still stays connected.
The watcher names the reason. A change inside a generic function, a `const` or `async` function
and a function with an attribute such as `#[inline]` also build whole.
[The command reference](https://github.com/LyraCoreProject/lyracore-cli/blob/main/docs/commands.md#patched-functions)
has the full list.

The patched functions are in the Host's memory, and the Module in the database is the last whole
build. The watcher publishes a whole build of your source when it starts. If the Host stops while the
watcher runs, the next save cannot be published. Stop the watcher with Ctrl+C and run
`lyracore dev watch` again: it starts the Host and publishes a whole build of your source.

To patch functions, the watcher builds from a copy of the Module source in which every item is
public. That build does not report a use of a private item from another module; `lyracore
preflight`, the tests and CI do. `lyracore dev watch --whole` builds your own files as one crate
on every edit, as the watcher did before.

If a Realm started by `dev up` is already running, stop it first with `lyracore dev down`. That
one switch ends the World Sessions that were open. Ctrl+C stops the watcher and leaves the Realm
running. `lyracore dev down` stops the Realm. Accounts, Characters and items are kept. Living creatures
start again at their spawn points, running fights end, and a dead creature keeps its respawn time.

## What it reloads

- **Code.** Any change to reducer bodies and the functions they call. Code that runs when the Host opens
  the Realm, such as `module/src/shard_start.rs` and the placement of creatures, is loaded but does not
  run on a reload. To see it run, use the commands under [Refused changes](#refused-changes): `dev up`
  publishes the code, and the next start runs it.
- **Additions the Native Host does not use.** A reload can add a table, an index or a reducer, and
  can change or remove a reducer. When a table changes, the watcher then runs
  `debug_repair_after_publish`, as `dev up` does, to seed the new table and arm its schedule. An
  edit to seed data or to a schedule's interval changes no table, so the reload does not apply it. The
  repair runs again when you stop the Realm with `lyracore dev down` and start `lyracore dev watch`. It
  adds missing rows and rearms some schedules. Most existing seed rows and some intervals keep their
  old values.

## What it will not reload

- **A build that fails.** The current Module keeps running. Fix the source and save again.
- **The arguments of a reducer the Host calls, or a table it reads.** These are the reducers named
  `native_…` and the tables whose accessor is named `game_native_…`, stored as
  `volatile_game_native_…` when they are volatile. The Host was compiled against their layouts, so it
  refuses a reload that changes one, and a new or removed `native_…` reducer or `game_native_…` table. You can edit the body of
  such a reducer.
- **A Volatile Table that is not listed.** A table stored as `volatile_…` must be in `VOLATILE` in
  `module/src/restart_tables.rs`, or the Host refuses the reload and names the table. A new one starts
  empty, and its Shard Start code runs when the Host next opens the Realm. See
  [Volatile Tables](./danger-zones.md#volatile-tables).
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

## Changes that need no Module edit

`lyracore packages config NAME KEY VALUE` changes a value a Package exposes as Package Config. It
writes one row through the running Module. A Rust constant still needs a code edit.

`lyracore packages apply` is a separate workflow from the watcher. It builds Package artifacts that are
missing or stale, applies Package Deltas and Runtime Scripts, and builds and publishes the Module when
an installed Package has Rust source or a Package Teardown is pending.

## Disk use

The build cache is in `.lyracore/dev-reload-target/`, and the public copy of the Module source in
`.lyracore/dev-reload-source/`. Keep both between edits.

A reload of function bodies writes nothing to the Realm's data. A whole reload writes the old
and the new WASM to the local commit log, about 68 MB with the current 34 MB development
artifact. The Native Host keeps the two newest valid snapshots to recover from, as in every Realm, and
removes older history. Accounts, Characters, items and
the installed Module stay in what it keeps.

This is not a fixed disk quota. Large transactions, snapshot work and cleanup errors can leave
more on disk, and the Host logs a cleanup failure and keeps the recovery files. Do not delete
individual commit-log files from `.lyracore/native-data/` of a Realm you intend to keep.
The [disk policy](./operations/disk-policy.md#history-pruner) gives the retention rules.

Before you change the SpacetimeDB pin, test recovery with the new Host on a disposable copy of
the stopped Realm's data directory.
