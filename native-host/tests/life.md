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
Each cold update closes the old connections. Schedule downtime for the Realm
and run the usual Operator repair after every Shard has started.

The process launched with `start` supervises a child Host on the same arguments,
ports and storage. Send SIGTERM or SIGINT to the supervisor for a planned stop.
The watchdog sends a writer job every half second. Set `LYRACORE_WATCHDOG_SECONDS`
to allow for the longest legitimate startup or import call. The default is 120.
On timeout the Host is killed, so the usual crash recovery limits apply.
Repeated restarts wait 1, 2, 4 and up to 60 seconds, resetting after five minutes.

## Convert a Realm of LyraCore 0.1

The rules of LyraCore 0.1 are a WASM Module. The Host gives the Shards of such a Realm native rules in
place, and they keep their rows. Stop the Realm, copy its data directory, install the library as above,
then run

```sh
LYRACORE_RULES_DIR="$rules" spacetimedb-standalone convert --data-dir "$data" --rules "$digest" --check
LYRACORE_RULES_DIR="$rules" spacetimedb-standalone convert --data-dir "$data" --rules "$digest"
```

With `--check` it only tries the change. It names every Shard that refuses, with each table that has rows
and that the new rules do not declare. The files of the Shards stay byte for byte the same. The files in
`control-db/` change at each start of the Host too, and their content stays the same.

Without `--check` it tries the change on every Shard first, then saves one Shard after the other, each in
one transaction. After an interruption each Shard has either its old or its new rules, and a second run
finishes the rest. That also holds for a full disk: the log of a Shard grows by about the size of the old WASM
Module. The exit status is 0 only when every Shard has the new rules on disk. The command makes no
backup, and LyraCore 0.1 cannot open a converted Shard.

A Host with `LYRACORE_RULES_DIR` does not start on a Realm that still has a WASM Module. It opens no Shard and
no port, and ends with status 78. Its watchdog does not start it again.

## Loopback test

Use a disposable Host checkout and the bindings checkout containing the sample
Module. From the Core root with the Host toolchain active, set `CARGO_TARGET_DIR`
to an absolute scratch directory, then run

```sh
python3 native-host/prepare-host.py --checkout "$host"
cargo build --locked --manifest-path "$host/Cargo.toml" -p spacetimedb-standalone
python3 native-host/tests/life.py "$bindings"
```

The test extends a private copy of the sample with lifecycle reducers, a saved
schedule, a history table and injected failures. It starts a Host on loopback,
updates and reopens two Shards, removes the tables of a Package and brings them
back, and makes a rule hang twice.

`native-host/tests/convert.py "$bindings"` converts a Realm of two Shards in the same way. It needs the target
`wasm32-unknown-unknown`. It compares the files after each refusal, kills the command at 30 moments and cuts its
last write at 12 places.
