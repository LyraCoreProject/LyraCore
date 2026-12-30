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
