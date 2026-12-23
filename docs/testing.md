# Testing

Every check runs on GitHub's runners. Rust and Runtime Scripts run on draft pull requests, forks
included. Module durable and the Native Host checks take about half an hour, so a PR runs them
once, when the `full-ci` label is added, subject to the path filters in the workflows. Later
pushes skip them; to run them on a new head, remove the label and add it again. This page tells you
how to reproduce a CI failure: run the failing step from the workflow, not every command. A green
unit tier does not prove the durable tier, and neither proves what a real client shows.

## Prerequisites

- Rust through rustup. `rust-toolchain.toml` pins the toolchain, and rustup installs it on the first
  `cargo` call in the checkout.
- On Linux, a C toolchain, `pkg-config` and the OpenSSL headers (`build-essential pkg-config
  libssl-dev` on Ubuntu). macOS needs only the Xcode Command Line Tools.
- For the durable tier and schema checks: the SpacetimeDB CLI on `PATH` as `spacetime`, at the
  version `.github/actions/setup-spacetime` installs, with the matching standalone.
  [`quickstart-source.md`](./quickstart-source.md) gives the install. Durable test fixtures also accept
  `SPACETIME_BIN` to locate the CLI.
- For the Runtime Script check: Bun, at the version `.github/workflows/runtime-scripts.yml` installs.

None of the tiers needs your own client or a world database. Tests that do need one are ignored by
default (see [Client data](#client-data)).

## Unit tier

`scripts/check` holds its commands in six stages: `fmt`, `scans`, `clippy`, `module-tests`,
`packages` and `tools`. `.github/workflows/rust.yml` runs them in five jobs, side by side, so one
push reports every stage that fails. `scripts/check clippy` runs a stage where you are, and
`scripts/check --dry-run clippy` prints its commands, so that you can run the one that failed. No
SpacetimeDB node runs. The wasm check builds the feature set `lyracore publish` builds, so keep
`--features=debug_reducers` on it.

`scans` runs the Architecture Tests in `crates/lyracore-source-scan`. They read the source as text
and build nothing of the Module, so the stage takes seconds. Run `scripts/check fmt scans` before
every push.

The `packages` stage builds the Module with every Official Package installed, so a core change that
breaks one fails before the Package's next publish. It needs `LYRACORE_OFFICIAL_PACKAGES`, a checkout
of `LyraCoreProject/packages`; `scripts/packages-ref` prints the ref that pairs with your branch.

The Module unit tests decode Meld's example requests from
`module/tests/fixtures/editor-requests.json` with the SATS JSON decoder. When an Operator edit
changes, update Meld and regenerate the examples in that checkout with
`go test ./internal/vmangos -run TestLyraCoreRequests -update`. Copy
`internal/vmangos/testdata/lyracore-requests.json` to the Module fixture and update
`.lyracore-editor-rev` to the Meld commit that carries it.

## Durable tier

`.github/workflows/module-durable.yml` runs it. Durable tests in `module/tests/` are `#[ignore]`d
because each starts its own SpacetimeDB standalone on a free loopback port, publishes the Module
and calls reducers. The `lyracore-test-support` crate owns that fixture. Standalone logs go to
`lyracore-standalone-logs` under the system temp directory.

Upstream SpacetimeDB has no [Shard Start](../CONTEXT.md#realm-topology) and keeps the rows of Volatile
Tables on disk. The fixture build therefore starts its Shard at the end of `init`. A test that needs a
second start calls `Standalone::start_shard_again`.

Build the Module first, so a build failure shows before any fixture starts. Then run one target:

```bash
cargo build --release --target wasm32-unknown-unknown -p lyracore-module --features=debug_reducers,package_test_fixture,conformance_test_fixture
cargo test -p lyracore-module --test weather -- --ignored
```

The Deadmines targets need the separately installed dungeons Package, so CI skips them.
`scripts/durable-test-targets.py` assigns targets to the CI jobs by the durations in
`.github/durable-test-seconds.json`; refresh them with `scripts/durable-test-seconds.py RUN_ID...`; its
`--help` says how. One job owns `native_conformance`, whose weight is set by hand in that file.
`native_debug_gate` builds the Module with other features, and this replaces the fixture build, so
the workflow runs it in the last group and no other target rebuilds the fixture. Keep a step that
needs the fixture build out of that group, or expect about 100 seconds more.

The `debug_accelerate_session_reaper` control is for disposable test instances; its shorter interval
persists if used on an existing Shard.

What a fixture does not tell you when you write a durable test:

- A fixture row names the published SQL column, where a digit suffix gets an underscore: the field
  `data0` is the column `data_0`.
- SpacetimeDB refuses SQL writes to a scheduled table. Stop a schedule with `debug_clear_schedule`,
  and add a new schedule table to that reducer.
- `debug_advance_virtual_clock` advances no further than the next 50 ms boundary. Use
  `debug_advance_roll_batch` for whole 50 ms steps.
- Most fixtures import no `game_faction_template` rows, so two units read as neutral. A test that
  needs a friend or an enemy inserts the templates, as `module/tests/party_area_auras.rs` does.

## Native protocol tier

`.github/workflows/native-host.yml` builds the pinned SpacetimeDB Host extension, then runs the real
Module through WoW TCP connections. These checks own temporary standalone processes and data
directories. They do not use an existing Realm. Run the failing step from the workflow. A local run
builds the Host with `python3 native-host/prepare-host.py --checkout .lyracore/native-host/SpacetimeDB --build`
and the Module as the workflow's `module` job does, then runs
`python3 native-host/check.py --host <binary> [CHECK...]`.

`check.py` runs named checks. Without names it runs every shared check on one seeded Disposable
Host; `--list` prints the names. Checks run in the order of the registry, not the order of the
names. After each shared check, the runner ends its World Sessions, deletes the Characters it
created and writes back the rows the check recorded with `host.restore()`. Creatures that a check
spawns stay in the world. The shared checks must pass in the registry order, in the reverse order
and one at a time. Checks that are not shared (`reload`, `retention`, `volatile-tables`,
`shard-start`, `shard-stop`, `split-shard-stop`, `crash`, `recovery`, `admission-wait`,
`slow-readers`, `restart`, `accept-recovery` and the Shard checks) get their own Host; the workflow
groups them.

`native-host/check.py` retains Host and transport properties: TCP, the Login Queue, crash recovery,
slow readers and World Session replacement. Move gameplay checks into recorded conformance
scenarios one Behavior at a time as that Behavior enters the Feature Ledger. Remove a gameplay
check from `check.py` once its recorded scenario covers it. Existing checks stay until replaced;
this rule does not require a bulk migration. New gameplay checks belong in conformance.

To add a Host or transport check, write `check_<name>(host)` in `native-host/check.py` and add it
to `SHARED`. `host.enter_world(name)` creates an Account and a Character and returns its World Session.
`native_and_peer(host)` gives the common pair of Characters, Native and Peer, and `spawn()` returns
the guid of the creature it spawns. Before a check changes a seeded row, such as a creature template
or a spell, call `host.restore(table, condition, columns...)`; the runner writes the row back after
the check. Call it the same way before you insert a row that another check could meet, such as a
faction template; the runner then deletes that row. `native-host/host.py`
holds the Disposable Host; `native-host/headless.py` holds the Headless Client and packet decoders.

`native-host/load.py` and `native-host/unit_bench.py` measure movement load and unit cost; their
`--help` gives the arguments. [ADR 0012](./adr/0012-narrow-unit-rows.md) §2 states the phases of the
unit-cost run and what each value means.

The independent Benilla codec checks and opcode inventory are described in
[`benilla-compatibility.md`](./benilla-compatibility.md).

### World Editor

The Native Host and Release workflows run the `editor` job against the pinned Meld commit.
Native Host also accepts a different full Meld commit SHA on manual runs. Release checks the
Host, Module and importer from the archive. Both jobs compare the request fixture with Meld's copy.

To reproduce the job, use the Go version in Meld's `go.mod` and run

```sh
python3 native-host/editor.py --host <host> --module <module.wasm> --importer <lyracore-importer> --meld <Meld-checkout>
```

The driver creates a Disposable Host and a one-row World Source. Meld uses synthetic client
tables to open a region, save edits and verify a refused batch. The driver kills the Host,
starts it on the same data and runs the read checks again. A skipped live test fails the job.
This checks the Go backend. The desktop and the game client need separate checks.

## Conformance

[`conformance/README.md`](../conformance/README.md) owns the tier 1 scenarios, the baseline, the
signature ratchet, the evidence contract and the scoreboard. See
[ADR 0005](adr/0005-1-12-conformance.md) for repository ownership. Tier 1 runs in the durable tier
as `native_conformance`. Fixture world entry requires `conformance_test_fixture`; normal
publication excludes it. `native_debug_gate` checks that native fixture entry stays behind that
feature: it builds with only `debug_reducers`, the feature set `lyracore publish` uses, and checks
that the Module does not export fixture entry.

For each new or changed Behavior, whoever dispatches the work assigns the scenario author and
implementer to different people or agents. The scenario author records the scenario in a harness
PR. The implementer's core PR description names the Behavior and role, and links that harness PR
if one exists. An implementer reports suspected scenario defects to the author. Implementation work
never edits the scenario, Golden Trace or Equivalence Rules to obtain a pass.

After you change one scenario's signatures, run `./conformance/baseline <scenario>` and review the
baseline diff in the same PR as the Behavior change.

## Runtime Scripts

`.github/workflows/runtime-scripts.yml` runs `bun install --frozen-lockfile` and `bun test` in
`datascripts/`.

## Client data

These ignored tests read data you own. Set the variable, then run the test with `--ignored`.

| Variable | Holds | Tests |
| --- | --- | --- |
| `LYRACORE_CLIENT_DATA` | your 1.12.1 client's `Data/` directory | the terrain slice self-checks in `importer/src/terrain.rs` |
| `LYRACORE_TEST_DBC` | the DBC files of a build 5875 client | the spell catalogue tests in `importer/src/spell.rs` |
| `LYRACORE_VMANGOS_SQLITE` | a locally fetched vmangos SQLite snapshot | real-source importer tests |

For example:

```bash
LYRACORE_CLIENT_DATA=/games/WoW-1.12.1/Data cargo test -p lyracore-importer terrain -- --ignored
```

The complete creature import test loads the local SQLite snapshot and client catalogues into a
private SpacetimeDB node, checks every source position, waits for the shared-world population, and reimports
the populated roster:

```bash
LYRACORE_VMANGOS_SQLITE=/path/to/mangos.sqlite LYRACORE_TEST_DBC=/path/to/client/Data \
  cargo test -p lyracore-importer full_world_source_loads_every_definition_and_spawn_locally -- --ignored
```

Run the terrain check before an `--apply` after you change a profile anchor.

A Package test runner sets `LYRACORE_TEST_CORE` to the Core checkout it builds against.

## Verification ladder

Each check establishes a different property, and a lower rung does not prove a higher one. A codec
test does not establish native TCP behaviour, and a protocol check does not establish real-client
presentation or world capacity.

| Check | Command or source | Establishes |
| --- | --- | --- |
| Architecture Tests | `scripts/check scans` | Structural rules of the source that no behavior test can see |
| Module and protocol tests | `cargo test -p lyracore-module --lib --features=debug_reducers`, `cargo test -p lyracore-protocol` | Gameplay calculations and packet layouts |
| Durable Module tests | `module/tests/` with `--ignored` | Transactions in disposable Shards |
| Build and schema | `./lyracore preflight` | The publish feature set and offline schema extraction |
| Native protocol | `native-host/check.py --host <binary>` | TCP authentication, requests, committed state and emitted packets |
| Login Queue | Add `admission-wait` | Admission Gates and a waiting client kept connected past 90 seconds |
| Crash recovery | Add `recovery` | Restart with durable Character and inventory state, connection cleanup and fresh AOI |
| Slow readers | Add `slow-readers` | A blocked output connection closes while another client stays responsive |
| Movement load | `native-host/load.py` | Throughput, latency and final observer positions for the stated fixture |
| Unit cost | `native-host/unit_bench.py` | Reducer time, rows and index entries written, commit log growth and Host CPU per phase ([ADR 0012](./adr/0012-narrow-unit-rows.md) §2) |
| Real client | WoW build 5875 | Presentation and client interaction |

The load check uses the full Module with seed fixtures, pre-established world-session keys and
synthetic Characters, and it imports no world and runs no Package AI. A movement throughput result
is not a concurrent-Character capacity claim. The Host can skip a queued heartbeat for a slow
reader or a distant observer, so the final stop check verifies that every expected observer
receives the final position. [`full-module-1000.json`](../native-host/results/full-module-1000.json)
is a recorded run with the Module and Host binary hashes.

A live stack, a real client and a load run each catch what the tiers above cannot. The
`verify-lyracore` skill drives those checks, and
[its checklist](../.claude/skills/verify-lyracore/checks.md) says what a person must see on a real
client.

`dev smoke` fetches the wire harness that `.wire-harness-rev` pins into the ignored
`.lyracore/wire-harness/<sha>/`. A harness change is a harness release and a pin bump, never a
patch to that cache from a LyraCore pull request.
