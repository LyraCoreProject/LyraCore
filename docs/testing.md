# Testing

Rust and Runtime Scripts run on draft pull requests, forks included, on GitHub's runners. Module
durable and the Native Host checks run on Boat VMs, which the plan limits by starts, so a PR runs
them once, when the `full-ci` label is added, subject to path filters. Later pushes skip them; to run
them on a new head, remove the label and add it again. The Native Host unit tests still run on every
ready push. Pushes to `main` run every workflow on GitHub's runners. This page lists the commands so you
can reproduce a CI failure. Do not run them all before a PR; CI does. A green unit tier does not
prove the durable tier, and neither proves what a real client shows.

## Prerequisites

- Rust through rustup. `rust-toolchain.toml` pins 1.97.1 with rustfmt, clippy and the
  `wasm32-unknown-unknown` target, and rustup installs them on the first `cargo` call in the
  checkout.
- On Linux, a C toolchain, `pkg-config` and the OpenSSL headers (`build-essential pkg-config
  libssl-dev` on Ubuntu). macOS needs only the Xcode Command Line Tools.
- For the durable tier and schema checks: the SpacetimeDB CLI 2.14.0 on `PATH`
  as `spacetime`, with the matching standalone. [`quickstart.md`](./quickstart.md) gives the
  install. Durable test fixtures also accept `SPACETIME_BIN` to locate the CLI.
- For the Runtime Script check: Bun 1.4.3.

None of the tiers needs your own client or a world database. Tests that do need one are ignored by
default (see [Client data](#client-data)).

## Unit tier

From `.github/workflows/rust.yml`. No SpacetimeDB node runs.

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test -p lyracore-conformance -- --nocapture
cargo test -p lyracore-conformance --example scoreboard --example audit --example run --example baseline
python3 -B -m unittest discover -s conformance/tests -p 'test_*.py'
python3 -B -m unittest discover -s native-host -p 'test_*.py'
cargo test -p lyracore-protocol --example benilla_inventory
python3 -m unittest discover -s importer/scripts/tests -v
cargo test -p lyracore-importer
cargo test -p lyracore-migrator
cargo test -p lyracore-module --lib --features=debug_reducers
cargo test -p lyracore-module --test build_script
cargo test -p lyracore-module --test native_debug_gate
cargo test -p lyracore-module --test native_conformance
cargo test -p lyracore-module --test notification_tables
cargo test -p lyracore-module --test package_api_lint
cargo test -p lyracore-package-delta
cargo test -p lyracore-protocol
cargo test -p lyracore-shared
cargo test -p lyracore-test-support
bash importer/scripts/import-world-sql-test.sh
bash importer/scripts/import-manifest-smoke.sh
cargo check --target wasm32-unknown-unknown -p lyracore-module --features=debug_reducers
```

The wasm check builds the feature set `lyracore publish` builds. A default-feature check would skip
the published debug reducers.

CI also builds the Module with every Official Package installed, so a core change that breaks one
fails before the Package's next publish. To run the same check, link each Package from a checkout of
`LyraCoreProject/packages` into `packages/`, run `cargo test -p lyracore-module --test package_api_lint`,
and repeat the wasm check. The named test checks all installed Package source files; the Wasm
compile checks their types and generated registrations.

## Durable tier

From `.github/workflows/module-durable.yml`. Durable tests in `module/tests/` are `#[ignore]`d because
each starts its own SpacetimeDB standalone on a free loopback port, publishes the Module with
`--features=debug_reducers,package_test_fixture,conformance_test_fixture`, calls reducers and reads
the result. The `lyracore-test-support` crate owns that fixture. Standalone logs go to
`lyracore-standalone-logs` under the system temp directory.

The fixture talks to its node directly. SQL statements, reducer calls, publishing, the Module
definition and Module logs go over HTTP, and subscriptions go over a WebSocket. It runs the
`spacetime` CLI only to start the node. SQL cells keep the text and subscribed rows the JSON shape
that the 2.14 CLI printed, because the expected values in tests are written in them.

Build the Module first, so a build failure shows before any fixture starts. Then run one target:

```bash
cargo build --release --target wasm32-unknown-unknown -p lyracore-module --features=debug_reducers,package_test_fixture,conformance_test_fixture
cargo test -p lyracore-module --test weather -- --ignored
```

CI runs every target in two parallel jobs with one test thread per core and `--skip deadmines`.
PR runs use large Boat VMs; pushes to `main` use GitHub's runners. A push to `main` skips the durable workflow when it touches only Markdown,
`docs/` or `.claude/`. A PR skips both durable and Native Host when it touches only those paths,
`conformance/features/**`, `conformance/*.py`, `conformance/tests/*.py`, the `conformance/run`,
`baseline`, `scoreboard` and `audit` launchers, or `conformance/reports/**`. Each skipped workflow
saves its Boat starts. These files operate tooling, recorded reports and the Feature Ledger; tier 1
reads its committed baseline and compiles its Rust support directly. Rust still tests the Python
tooling, conformance crate, Feature Ledger and examples on every PR, including replay of the
committed audit report. A push to `main` still reads the ledger for the scoreboard. Changes to
`conformance/support/`, `tier1-baseline.json`, `examples/` or `src/`, and any changes to `module/`,
`scripts/` or `.github/` code, still select the full workflows on ready PRs.
The Deadmines targets need the separately installed dungeons Package. CI runs the
[taxi Behavior](../conformance/features/taxi/taxi_single_hop.toml) against its committed tier 1
signature baseline. The bundled route fixture removes its imported-data requirement.

CI runs `populated_old_module_upgrades_without_clearing` separately. It builds the Module at
`859c7257c74d2c371dea8ed743cfbccd596cac11` once and caches that Wasm under the commit and patch. Before the
build it applies [`upgrade-baseline.patch`](../module/tests/fixtures/upgrade-baseline.patch), which
adds `debug_clear_schedule`: SpacetimeDB 2.14 refuses SQL writes to scheduled tables, so the test
stops the baseline's schedules through that reducer. It sets
`LYRACORE_TEST_BASELINE_WASM` to the Wasm and publishes the current Module over the populated
fixture without clearing it. Character, entity, spell and effect rows must survive; new spell fields
must receive their migration defaults. The fixture includes nonzero combo scaling and checks live
emote delivery. Other durable runs must skip that test unless the baseline Wasm is available.

`scripts/durable-test-targets.py` assigns targets by the durations in
`.github/durable-test-seconds.json`, longest first to the least loaded job. It includes every current
target once and estimates 20 seconds for a new target. `job_seconds` reserves extra time for the
steps one job runs alone. The durations come from the runs in `source_runs`, two runs of the two
`boat-large` jobs, and they move by a minute or more between runs, so refresh them from several
PR runs; `main` runs on other machines. One job owns `native_conformance`. Its weight is set by hand
to 1070 seconds: main run 45128465429 measured 676 seconds before the ranged swing contexts added
about 390.

The job warms the Module compile cache with `gm_level` before the suite. The first publish compiles
the Module into the shared Wasm cache, about 15 to 45 seconds on a default VM, and without
the warm-up the first target in each job pays it. `native_debug_gate` builds the Module with other
features, and this replaces the fixture build, so the suite runs it last in its job and no other
target rebuilds the fixture. Keep a step that needs the fixture build out of that job, or expect
about 100 seconds more.

To refresh the estimates, run `python3 scripts/durable-test-seconds.py RUN_ID...` with the ids of
several successful runs of the current workflow, for example from `gh run list --workflow "Module
durable tests" --branch main --status success`. It needs an authenticated `gh`. It records each
target's median duration, from its `Running tests/…` line to the next one, because the log
interleaves stdout and stderr and a `test result` line can land after the next target starts. For
each job it records the median time of the steps only that job runs: the CI script tests, the IDC
check, the items reimport and the populated-upgrade check. Runner noise in the common steps stays
out of the table. It lists the runs in `source_runs`. Run `python3 -m unittest discover -s
scripts/tests` to check that the assignment covers every target once and that every shard in the
workflow exists.

The Session expiry test checks the five-minute production interval before it shortens the schedule
on its private fixture. It then checks two real scheduled cleanups without a five-minute wait.
The Operator-only `debug_accelerate_session_reaper` control is for disposable test instances;
its shorter interval persists if used on an existing Shard.

## Native protocol tier

`.github/workflows/native-host.yml` builds the pinned SpacetimeDB Host extension with Rust 1.97.1,
then runs the real Module through WoW TCP connections. These checks own temporary standalone
processes and data directories. They do not use an existing Realm.

```bash
python3 native-host/prepare-host.py --checkout .lyracore/native-host/SpacetimeDB --build
(cd .lyracore/native-host/SpacetimeDB && CARGO_PROFILE_RELEASE_DEBUG=0 CARGO_PROFILE_RELEASE_LTO=false cargo +1.97.1 test --release --locked -p spacetimedb-standalone --lib native_world::)
cargo build --locked --release --target wasm32-unknown-unknown -p lyracore-module --features=debug_reducers,package_test_fixture
python3 native-host/check.py --host .lyracore/native-host/SpacetimeDB/target/release/spacetimedb-standalone
python3 native-host/check.py --host .lyracore/native-host/SpacetimeDB/target/release/spacetimedb-standalone recovery reload
```

CI builds the Host once and reuses the binary until `prepare-host.py`, the Host toolchain, a
patch or a file in `native-host/src` changes. A parallel job runs the patched Host's
`compile_cache`, `retention` and delivery `feed` unit tests in the SpacetimeDB checkout with the
Host toolchain. Those tests read only the same inputs, so after a pass the job skips them until an
input or the workflow changes. The Module includes `delivery_rows.rs` in its own tests, which run
on every Module change.

`check.py` runs named checks. Without names it runs every shared check on one seeded Disposable
Host. Give names to run only those checks, and use `--list` to print them. Checks run in the order
of the registry, not the order of the names. A shared check covers authentication, Character
lifecycle or one gameplay path listed in [the architecture](./architecture.md#native-protocol-coverage).
After each shared check, the runner ends its World Sessions, deletes the Characters it created and
writes back the rows the check recorded with `host.restore()`. The shared checks pass in the
registry order, in the reverse order and one at a time. Creatures that a check spawns stay in the
world. The runner prints `PASS` or `FAIL` with the check name, and for a failure the Host log lines
written during that check.

These checks get their own Host. CI runs the shared checks and these checks in five parallel jobs:

| Check | Covers |
|---|---|
| `reload` | Development reload with connected clients |
| `retention` | History cleanup, crash recovery and snapshot fallback during development reload |
| `admission-wait` | Login Queue waits longer than 90 seconds |
| `recovery` | A killed Host restarts with durable Character state, connection cleanup and fresh AOI |
| `slow-readers` | A blocked output connection closes while another client stays responsive |
| `accept-recovery` | The listeners recover after descriptor exhaustion |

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
Native builds use no generated Gateway bindings.

The reload check changes the WASM program hash with a custom section and replaces the Module
20 times under the development Host's definition check and confirms each installed program hash.
Two Headless Clients exchange movement and pings during each replacement and retain their World
Sessions, movement Relays, Speech and items. It also checks malformed WASM and a private-table
rename, which must fail with the development compatibility error in the running Host.
This check preserves gameplay semantics; it does not measure source rebuild time. The patched
Host's `spacetimedb-schema` tests named `development_reload` cover reducer argument changes and
private table additions that ordinary automatic migration permits.

For a Linux movement load measurement, run
`python3 native-host/load.py --host <binary> --clients 1000 --seconds 30 --group-size 16`. The
report includes Host and driver CPU, sampled RSS, latencies, closed connections and final observer
positions. This fixture has no imported world or
Package AI, so it does not establish populated-world capacity.

For what units cost a Shard, run
`python3 native-host/unit_bench.py --host <binary> --label <commit>`. It writes
`native-host/results/unit-cost/<date>-<commit>.json`. Compare two results from one machine with
`--compare a.json b.json`. [ADR 0012](./adr/0012-narrow-unit-rows.md) §2 states its phases and
what each value means.

The independent Benilla codec checks and opcode inventory are described in
[`benilla-compatibility.md`](./benilla-compatibility.md).

## Conformance

Tier 1 starts a disposable local Shard and drives native reducers through an Operator WebSocket
connection. `connection_identity` compares ping and name-query replies with the pinned harness's
Golden Trace. `taxi_single_hop` uses the bundled route fixture described in the
[conformance data setup](../conformance/README.md#taxi-data). `bank_slot_purchase` uses a
synthetic banker; `two_character_visibility` uses one Account and fixture connection per
Character with a shared virtual clock. The same target checks preserved login
credentials, later-transaction packet delivery and the known-flight-node debug reducer. Fixture
world entry requires `conformance_test_fixture`; normal publication excludes it.
See [ADR 0005](adr/0005-1-12-conformance.md) for repository ownership.

```bash
export CARGO_TARGET_DIR="$HOME/.cache/lyracore-scratch/conformance/target"
export TMPDIR="$HOME/.cache/lyracore-scratch/conformance/tmp"
mkdir -p "$TMPDIR"
cargo test -p lyracore-module --test native_debug_gate
cargo test -p lyracore-module --test native_conformance -- --ignored
cargo test -p lyracore-module --test native_debug_gate -- --ignored
```

The [Feature Ledger](../conformance/README.md) has its own Architecture Test:

```bash
cargo test -p lyracore-conformance -- --nocapture
cargo test -p lyracore-conformance --example scoreboard --example audit --example run --example baseline
python3 -B -m unittest discover -s conformance/tests -p 'test_*.py'
cargo test -p lyracore-protocol --example benilla_inventory
```

The first command checks every Behavior file, its dependencies, the harness dependency pin and
all scenario references through `wire_client::catalogue`. Missing scenarios and mismatched
Behavior ids fail. The inventory command checks retained Rust evidence declarations.
These checks do not establish that a Behavior passes its required verification rungs.
The tier 1 test writes `.lyracore/conformance/tier1.json` and requires each scenario's harness
revision, scenario hash, and rule and data signature sets to equal
`conformance/tier1-baseline.json`. New and removed signatures fail.
After changing one scenario's signatures, run `./conformance/baseline <scenario>`. It runs that
scenario's durable test and replaces only its entry from the new comparison. To regenerate every
entry, run all tier 1 scenarios, then `./conformance/baseline`. Review the baseline diff in the
same PR as the Behavior change. The baseline does not affect comparator classification or scoreboard results.
The [PR signature ratchet](../conformance/README.md#pull-request-signature-ratchet) separately
compares the committed baseline with the merge base. Added rule signatures fail when the scenario
hash and harness revision are unchanged. Removed signatures pass. New scenarios and changed
provenance pass as new measurements and appear in the job summary. A maintainer accepts a deliberate
addition with the GitHub PR label `conformance-accept-signature`; label changes rerun the check.
The workflow reads current labels from GitHub and runs trusted base code, with a read-only token
and no PR checkout or repository secrets. A maintainer creates the label before first use.
Use `./conformance/run <scenario>` for one tier 1 scenario, or add `--json` for grouped,
machine-readable differences and baseline changes. It runs only the named durable test. See the
[run output contract](../conformance/README.md#run-one-scenario).
`./conformance/evidence --test PACKAGE TARGET NAME --scenario <scenario>` shows each named test
failing at the merge-base with only the PR's test files applied and passing at the head, runs each
scenario, and prints one JSON evidence document; `--pr <number>` also writes it into the PR
description. See the [evidence contract](../conformance/README.md#pull-request-evidence).
The [clean machine workflow](../.github/workflows/clean-machine-conformance.yml) runs
`./conformance/run two_character_visibility` weekly on a cold Linux and macOS runner, and its job summary
lists the seconds each phase took.
For a local implementer check, run the changed scenario and `cargo fmt --all`. CI runs clippy,
all tier 1 scenarios and the full suite. Run one test locally only to reproduce a CI failure or
to see a new test fail before its fix.
Run the manual [Conformance Audit](../conformance/README.md#conformance-audit) for comparisons over
TCP on both servers. Run `./conformance/scoreboard` to join it with the Feature Ledger and the
latest Conformance Audit report. The scoreboard's example tests check counts, evidence freshness
and failure handling. See the
[scoreboard contract](../conformance/README.md#scoreboard) for inputs and output meanings.

For each new or changed Behavior, whoever dispatches the work assigns the scenario author and
implementer to different people or agents. The scenario author records the scenario in a harness
PR. The implementer's core PR description names the Behavior and role, and links that harness PR
if one exists. An implementer reports suspected scenario defects to the author. Implementation work
never edits the scenario, Golden Trace or Equivalence Rules to obtain a pass. See
[ADR 0005](adr/0005-1-12-conformance.md).

On pushes to `main`, the durable job that runs `native_conformance` produces
`./conformance/scoreboard --json` from its complete `.lyracore/conformance/tier1.json`, uploads both
files as `conformance-scoreboard-<commit>` for 90 days, and prints `--summary` in the job summary.
Whole targets stay on one shard, so this adds no scenario rerun. Low numbers never fail this step;
missing or malformed explicit evidence still fails. The summary shows evidence presence and state
counts beside pass totals: zero passes with absent evidence means unmeasured. Signature totals
include recorded stale evidence and are null when absent. CI commits no generated evidence.

The durable CI target discovery includes `native_conformance` automatically and runs every tier 1
scenario. Use the [taxi setup](../conformance/README.md#taxi-data) to run that test.
`native_debug_gate` checks that native fixture entry stays behind `conformance_test_fixture` and
that the check detects a missing or ineffective feature gate. Its durable test builds with only
`debug_reducers`, the feature set used by `lyracore publish`, and checks that the Module does not
export fixture entry. The normal durable Module build enables all three test features.

## Runtime Scripts

From `.github/workflows/runtime-scripts.yml`:

```bash
cd datascripts
bun install --frozen-lockfile
bun test
```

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
| Module and protocol tests | `cargo test -p lyracore-module --lib --features=debug_reducers`, `cargo test -p lyracore-protocol` | Gameplay calculations, packet layouts and Architecture Tests |
| Durable Module tests | `module/tests/` with `--ignored` | Transactions in disposable Shards |
| Build and schema | `./lyracore preflight` | The publish feature set and offline schema extraction |
| Native protocol | `python3 native-host/check.py --host <binary>` | TCP authentication, requests, committed state and emitted packets |
| Login Queue | Add `admission-wait` | Admission Gates and a waiting client kept connected past 90 seconds |
| Crash recovery | Add `recovery` | Restart with durable Character and inventory state, connection cleanup and fresh AOI |
| Slow readers | Add `slow-readers` | A blocked output connection closes while another client stays responsive |
| Movement load | `python3 native-host/load.py --host <binary> --clients 1000 --seconds 30 --group-size 16` | Throughput, latency and final observer positions for the stated fixture |
| Unit cost | `python3 native-host/unit_bench.py --host <binary> --label <commit>` | Reducer time, rows and index entries written, commit log growth and Host CPU per phase ([ADR 0012](./adr/0012-narrow-unit-rows.md) §2); `--compare a.json b.json` prints two results |
| Real client | WoW build 5875 | Presentation and client interaction |

The native checks create temporary keys, ports and data directories. The crash check kills its own
Host with a Character online; restart must clear stale connections, channel membership and AOI,
keep committed position and inventory, and permit world entry with the saved Session key.

The load check reads Linux `/proc` for Host CPU and sampled RSS. It uses the full Module with seed
fixtures, pre-established world-session keys and synthetic Characters, and it imports no world and
runs no Package AI. The Host can skip a queued heartbeat for a slow reader or a distant observer, so
the final stop check verifies that every expected observer receives the final position. Driver CPU
and loop delay are reported so a saturated driver is not mistaken for the Host's limit. A movement
throughput result is not a concurrent-Character capacity claim.
[`full-module-1000.json`](../native-host/results/full-module-1000.json) is a recorded run with the
Module and Host binary hashes.

A live stack, a real client and a load run each catch what the tiers above cannot. The
`verify-lyracore` skill drives those checks, and
[its checklist](../.claude/skills/verify-lyracore/checks.md) says what a person must see on a real
client.

`dev smoke` fetches the wire harness that `.wire-harness-rev` pins into the ignored
`.lyracore/wire-harness/<sha>/`. A harness change is a harness release and a pin bump, never a
patch to that cache from a LyraCore pull request.
