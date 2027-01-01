# Native Shard lifecycle

Set `LYRACORE_RULES_DIR` to an absolute, Operator-owned directory when starting the
Host. Stage each trusted build in a new directory under it named by the lowercase
SHA-256 digest of the library. Use `rules.so` on Linux or `rules.dylib` on macOS,
and write `receipt.json` beside it.

```json
{
  "sha256": "<64 lowercase hexadecimal digits>",
  "abi": 1,
  "version": "0.2.0",
  "platform": "x86_64-unknown-linux-gnu"
}
```

The platform is the Rust target triple. Use owner-only write permissions throughout.
The Operator must trust the library and its dependencies with the Host's privileges.
Finish installation before publishing. Never change an installed image in place.
Keep its receipt and image available across restarts. Without them the Shard stays closed until a publish.

Use the Operator's HTTP token. Send just the 64 digest bytes to
`PUT /v1/database/{name}?host_type=Native`, and the same body to
`POST /v1/database/{name}/pre_publish?host_type=Native` to plan an update.
The stored program is a BSATN pair of receipt JSON and V10, hashed together.
Each cold update closes the old connections. The old rules save first. If the save fails,
the Host refuses the update. If it panics, the update goes on from the save before it.
Schedule downtime for the Realm
and run the usual Operator repair after every Shard has started.

The process launched with `start` supervises a child Host on the same arguments,
ports and storage. Send SIGTERM or SIGINT to the supervisor for a planned stop.
The watchdog sends a writer job every half second. Set `LYRACORE_WATCHDOG_SECONDS`
to allow for the longest legitimate startup or import call. The default is 120.
On timeout the Host is killed, so the usual crash recovery limits apply.
The supervisor waits 1, 2, 4, 8, 16, 32 and 60 seconds between starts. After eight crashes in a row,
it reports the last exit and ends with status 78. A full disk has the same limit. If a Host ran for more
than five minutes, its crash starts a new count and the wait is one second again. SIGTERM or SIGINT
during a wait ends the supervisor at once with status 0. A Host that exits with status 78 ends it
at once with the same status.

In a Release, look above the last `(crash 1 of 8)` in `.lyracore/logs/spacetime.log` for the first error.
The next start of the supervisor moves that log to `spacetime.log.1`. See
[Crashes](../../docs/quickstart-release.md#crashes) for the other logs and the restart commands.

The foreground command passes status 78 to systemd. The [service](../../docs/quickstart-release.md#keep-the-realm-running)
uses `RestartPreventExitStatus=78` with `Restart=on-failure` so that systemd still retries other failures.

## Convert a Realm of LyraCore 0.1

The rules of LyraCore 0.1 are a WASM Module. The Host gives the Shards of such a Realm native rules in
place, and they keep their rows. Stop the Realm, copy its data directory, install the library as above,
then run

```sh
LYRACORE_RULES_DIR="$rules" spacetimedb-standalone convert --data-dir "$data" --rules "$digest" --check
LYRACORE_RULES_DIR="$rules" spacetimedb-standalone convert --data-dir "$data" --rules "$digest"
```

With `--check` it only tries the change. It names every Shard that refuses, with each table that has rows
and that the new rules do not declare. It also refuses rules that do not fit this Host. The files of the
Shards stay byte for byte the same, with one exception. A snapshot that is newer than its log, or damaged,
gets a name that marks it as invalid. Each start does that too. The files in `control-db/` also change at
each start, and their content stays the same. If a kill or a power cut left an unfinished snapshot there, named
`snap.*.generating`, the command and each start delete it and write a line to their log.

Without `--check` it tries the change on every Shard first, then saves one Shard after the other, each in
one transaction. After a kill or a power cut each Shard has either its old or its new rules, and a second run
finishes the rest. The exit status is 0 only when every Shard has the new rules on disk. The command makes
no backup, and LyraCore 0.1 cannot open a converted Shard.

The command also gives other native rules to a Realm that already has some. That is the way out when the running
rules fail every save, because the Host then refuses each publish. The stop fails too and ends with status 1, and
the command works after it. It does not run the old library. If a run is interrupted, finish it before you start
the Realm: a Host also starts when only some of the Shards have the new rules.

The log of a Shard grows by about the size of the old WASM Module, and by the size of each table that gets a new
column. If that makes the newest file of the log larger than 1 GiB, the Host also writes a new snapshot. If the
disk has less space than all Shards need, plus 64 MiB, the command refuses before it saves the first one. If the
disk still gets full during a save, free some space and run the command again. That also works if the disk gets full
twice, unless the second cut save left [more than 256 MiB](#a-log-file-with-only-the-start-of-a-save).

A disk can also damage what it saved long ago, and a power cut can lose an early part of the last writes and keep
a later one. If such a place is near the end of the log, no Host reads what follows it. The command then prints a
line like this to stderr, also with `--check`, and goes on. Each start writes it to the log of the Host, with the
identity of the Shard, until the Shard has saved something again.

```text
north: the log is damaged after transaction 304. It goes on after that, but the rest cannot be read. Those changes are lost
```

There is no line if nothing whole follows the damage. That looks like a last write that a power cut stopped, and
more than one change can be lost. If the damage is further from the end, and later than the newest snapshot, the
Shard does not open, and the command refuses. The next section describes damage at the start of the newest file.

A Host with `LYRACORE_RULES_DIR` does not start on a Realm that still has a WASM Module. It opens no Shard and
no port, and ends with status 78. Its watchdog does not start it again.

Before the first save, the command writes the [Realm Record](../../docs/danger-zones.md#the-realm-record). For a
Realm with a WASM Module the record says that the Realm came from 0.1. If a later Release wrote the record with a
higher Format Number, the command and each start refuse the Realm before they open anything.

## A log file with only the start of a save

The Host begins a new file of a log when the newest one is full, and when it opens a log that has a damaged end. A
crash, a power cut or a full disk can stop the first save into that new file. The Host then opens the Shard without
the file and keeps every complete save. It renames the file, for example from `00000000000000000021.stdb.log` to
`00000000000000000021.stdb.cut-1`, writes that to its log and never deletes it. The next save gets the number of the
one that was cut, as after any other cut save.

The Host does this only if all of this is true:

- The file is the newest one of the log, and its header is that of a new file.
- It begins as the save with its number does, and the end of that save is missing. The file is too short, or it has
  only zeros from a place before the checksum on.
- The save is not whole with another length. A damaged length can make a complete save look cut, also if only zeros
  follow it.
- No whole save follows.
- The index of the file is empty. It gets an entry only after the disk has the save.
- All files before it have whole saves without a gap, up to the number where this file begins.
- No complete snapshot has this number or a later one.

The Host reads the whole file to look for complete saves. It refuses a file of more than 256 MiB, and one with more
than 10 million places that look like a save. At that limit, one search takes about 3 seconds, and a start needs three
of them. The largest WASM Module measured so far has 198 MB and 791,000 such places.

`convert --check` only prints a line, and `convert` renames the file when it saves the Shard:

```text
north: the log file 00000000000000000021.stdb.log has only the start of its first save, as after a power cut. That save never finished, and no other one is lost. The Host gives the file another name when it opens the Shard
```

In every other case the first save was perhaps complete. The Shard then stays closed, the command refuses, and the
files stay as they are. The error names the reason:

```text
the first save in the log file 00000000000000000021.stdb.log is damaged, and it was perhaps complete: a complete save follows it
```

Then stop the Realm, copy its data directory and go back to a backup. Do not delete files of the log, because the
Realm could then open without changes that it had saved.

## Loopback test

Use a disposable Host checkout and the bindings checkout containing the sample
Module. From the Core root with the Host toolchain active, set `CARGO_TARGET_DIR`
to an absolute scratch directory, then run

```sh
python3 native-host/prepare-host.py --checkout "$host"
(cd "$host" && cargo test --locked -p spacetimedb-core --lib host::native::watchdog:: -- --test-threads=1)
cargo build --locked --manifest-path "$host/Cargo.toml" -p spacetimedb-standalone
python3 native-host/tests/life.py "$bindings"
```

The watchdog tests run the test program itself as a Host that fails. They shorten the waits and
the five minutes to test the limit and its reset in seconds.

`life.py` extends a private copy of the sample with lifecycle reducers, a saved
schedule, a history table and injected failures. It starts a Host on loopback,
updates and reopens two Shards, removes the tables of a Package and brings them
back, makes a rule hang twice, and publishes over rules that hold unsaved values.

`native-host/tests/convert.py "$bindings"` converts a Realm of two Shards in the same way, first one with a WASM
Module and then one whose native rules fail every save. It needs the target `wasm32-unknown-unknown`. It compares
the files after each refusal, and one of those is the refusal of a later Release's data. It kills the command at
30 moments and cuts its last write at 12 places. It also cuts the first save into a new file of the log, and the
repair after that. If a recovery fails, the control database from before it stays in
`$CARGO_TARGET_DIR/interrupted-control-db`.
