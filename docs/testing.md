# Testing

CI runs every check, so you need to run very little yourself: the test for your change, and
`scripts/check fmt scans` before a push. This page says what runs on a pull request, how to run one test,
and what each tier covers.

## What runs on a pull request

Every check runs on GitHub's runners, for a fork too. All but `host-tests` also run on a draft. The times
are what recent runs took.

| Check | When it runs | Time |
| --- | --- | --- |
| PR title | Each push and title edit | Seconds |
| Rust (`fmt`, `clippy`, `module-tests`, `packages`, `tools`) | Each push | 10 to 15 minutes |
| Runtime Scripts | Each push | 1 minute |
| Contribution check | Each push and description edit, for an author who cannot write to this repository | Under a minute |
| Conformance ratchet | Each push | Under a minute |
| Native Host, job `host-tests` | Each push, unless the pull request is a draft or changes none of the files the Host builds from | Up to 20 minutes |
| Module durable tests | The `full-ci` label | 45 to 70 minutes |
| Native Host, the other jobs | The `full-ci` label | About 30 minutes |
| Release, with the [update check](./releasing.md#the-official-release) | A change to `release.yml` or to the update check | About 30 minutes |

- **Only a maintainer can add the `full-ci` label.** They add it after review, once. Later pushes do not
  start these checks again.
- **On your first pull request, GitHub holds most workflows until a maintainer approves them.** Until then
  they are listed as waiting for approval. Nothing is wrong with your change.
- **`Startup failure` is not about your change.** GitHub did not start the workflow because of a repository
  setting. Leave it to a maintainer.
- Path filters skip checks that a change cannot affect. The Native Host and Module durable checks skip a
  change to documents, for example. The workflows in `.github/workflows/` hold the filters.

When a check fails, read its log, find the step that failed and run only that step. `scripts/check
--dry-run STAGE` prints the commands of a Rust job.

## Prerequisites

[`requirements.md`](./requirements.md) says how to install these.

- Rust through rustup. `rust-toolchain.toml` pins the toolchain and the Wasm target, and rustup installs
  them on the first `cargo` call in the checkout.
- On Linux, a C toolchain, `pkg-config` and the OpenSSL headers. macOS needs only the Xcode Command Line
  Tools.
- Python 3.11 or newer, for `scripts/check fmt` and the conformance commands.
- For durable tests, conformance scenarios and schema checks: the SpacetimeDB CLI, exactly 2.14.0, on
  `PATH` as `spacetime`. Durable test fixtures also accept `SPACETIME_BIN` to locate it.
- For the Runtime Script check: Bun, at the version `.github/workflows/runtime-scripts.yml` installs.

No tier needs a game client or a world database. Tests that do need one are ignored by default (see
[Client data](#client-data)).

## Run one test

| You changed | Crate | Tests |
| --- | --- | --- |
| `module/src/` | `lyracore-module` | Unit tests beside the source, durable tests in `module/tests/` |
| `crates/<name>/` | `<name>` | Beside the source, and in `tests/` where the crate has one |
| `importer/` | `lyracore-importer` | Beside the source, and in `importer/tests/` |
| `migrator/` | `lyracore-migrator` | Beside the source |
| `datascripts/` | none | `bun install --frozen-lockfile`, then `bun test`, in that folder |
| `scripts/`, `conformance/*.py` | none | `python3 -B -m unittest discover -s scripts/tests`, or `-s conformance/tests` |
| A shell script | none | `shellcheck --severity=warning <file>` |
| `native-host/` | none | See [Native protocol tier](#native-protocol-tier) |

**A unit test of the Module** runs without a database. The second command runs one test by its full path,
which the first one prints:

```bash
cargo test -p lyracore-module --lib --features debug_reducers -- --list | grep loot
cargo test -p lyracore-module --lib --features debug_reducers -- --exact <path::name>
```

**A durable test** publishes the Module to its own SpacetimeDB on a free port and calls reducers. It needs
no running Realm. These tests are ignored by default, so pass `--include-ignored`. The first word is the
file name without `.rs`:

```bash
cargo test -p lyracore-module --test weather -- --include-ignored --exact \
  forced_weather_is_per_zone_and_a_refusal_leaves_every_row_unchanged
```

**A test of another crate:** `cargo test -p lyracore-protocol <part of the name>`.

**A conformance scenario** compares the packets that the Module sends with a recording of the reference
server: `./conformance/run two_character_visibility`. On a clean GitHub runner this took 8 minutes on
Ubuntu and 13 on macOS, from the clone and the toolchain to the result. It exits 0 when the machine is set
up correctly.

To add a durable test, create `module/tests/<behavior>.rs` in the shape of a small neighbour such as
`module/tests/weather.rs`. Cargo finds a new file by itself.

## Unit tier

`scripts/check` holds its commands in six stages: `fmt`, `scans`, `clippy`, `module-tests`, `packages` and
`tools`. `.github/workflows/rust.yml` runs them in five jobs, side by side, so one push reports every stage
that fails. No SpacetimeDB node runs. The wasm check builds the feature set `lyracore publish` builds, so
keep `--features=debug_reducers` on it.

`scans` runs the Architecture Tests in `crates/lyracore-source-scan`. They read the source as text and build
nothing of the Module, so the stage takes seconds after its first build. Run
`scripts/check fmt scans` before every push. The `lyracore` launcher runs the column-name test from this
crate before `preflight` and `publish`, so that check does not build the Module.

### The `packages` stage

This stage builds the Module with every Official Package installed, so a Core change that breaks one fails
before the Package's next publish. It needs `LYRACORE_OFFICIAL_PACKAGES`, a checkout of
`LyraCoreProject/packages`; `scripts/packages-ref` prints the ref that pairs with your branch.

A Core change that breaks an Official Package needs a paired change in that repository, on a branch with
the same name as yours. A new field in a row struct that a Package builds is one example. CI looks for that
branch only in `LyraCoreProject/packages` itself. From a fork, open a pull request there too, link the two,
and ask a maintainer to push the paired branch. The `packages` job stays red until they do.

### World Editor fixture

The Module unit tests decode example requests of the World Editor, Meld, from
`module/tests/fixtures/editor-requests.json` with the SATS JSON decoder. When an Operator edit changes, update
[Meld](https://github.com/LyraCoreProject/Meld/tree/lyracore) and regenerate the examples in that checkout
with `go test ./internal/vmangos -run TestLyraCoreRequests -update`. Copy
`internal/vmangos/testdata/lyracore-requests.json` to the Module fixture and update `.lyracore-editor-rev` to
the Meld commit that carries it.

## Durable tier

`.github/workflows/module-durable.yml` runs it. Durable tests in `module/tests/` are `#[ignore]`d
because each starts its own SpacetimeDB standalone on a free loopback port, publishes the Module
and calls reducers. The `lyracore-test-support` crate owns that fixture. Standalone logs go to
`lyracore-standalone-logs` under the system temp directory.

A pull request from or into `native-rules` runs the native fixture. The build job compiles one
library per feature set, then the six groups share those libraries and a loopback Host. To run one
target locally, point `LYRACORE_TEST_FIXTURE_MODULE` at the directory that holds both.

```bash
fixture="$PWD/target/durable"
python3 scripts/build-durable-native.py "$fixture"
python3 scripts/build-durable-native.py "$fixture" --host-checkout "$PWD/target/durable-host"
LYRACORE_TEST_FIXTURE_MODULE="$fixture" cargo test -p lyracore-module --test weather -- --ignored
```

Only use a disposable Host checkout, as preparation resets it. The test binary binds to loopback
and leaves supervision to the test, so a crash test can kill the Host directly. A test that calls
`Standalone::start_for_strangers` sends anonymous requests to the Module through this binary.
The production Host refuses those requests at the HTTP port.

A Wasm file in the same variable selects the prebuilt Wasm fixture. Without the variable the harness
builds Wasm itself, as it does for the other feature sets in `native_debug_gate` on this path.

```bash
cargo build --release --target wasm32-unknown-unknown -p lyracore-module --features=debug_reducers,package_test_fixture,conformance_test_fixture
cargo test -p lyracore-module --test weather -- --ignored
```

Upstream SpacetimeDB has no [Shard Start](../CONTEXT.md#realm-topology) and keeps the rows of Volatile
Tables on disk. The Wasm fixture therefore starts its Shard at the end of `init`. A test that needs a
second start calls `Standalone::start_shard_again`. For Wasm, `LYRACORE_TEST_NATIVE_HOST` can name
a [Native Host](#native-protocol-tier) that loads a published Module once, where upstream loads it
four times. This Host also runs Shard Start on a restart. Anonymous Wasm tests always use upstream.

The Deadmines targets need the separately installed dungeons Package, so CI skips them.
`scripts/durable-test-targets.py` assigns targets to the CI jobs by the durations in
`.github/durable-test-seconds.json`; refresh them with `scripts/durable-test-seconds.py RUN_ID...`; its
`--help` says how. The last job runs only the white melee rolls of `native_conformance`, one test of 15 to
25 minutes; the other jobs skip it. On `main`, a `scoreboard` job joins the tier 1 evidence of both.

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

## Native rules replay

On Linux, run `scripts/native-replay` to compare the same Module built as WASM and as a native
library loaded by the Native Host. Both builds use this checkout.
Use `scripts/native-replay gameplay` for one case. The command prints the directory containing
`coverage.tsv` and `recordings/`. Pass a recording's JSONL path to the command to replay it on two
fresh stores and check both against the saved outcome. No Realm or client is needed.

The [replay job](../.github/workflows/native-replay.yml) on `native-rules` requires every registered
reducer, a successful row change for [100 gameplay reducers](../tests/native-replay/cases/gameplay.txt),
and detection of all planted faults. The list represents synthetic play. We have no player traffic
ranking. A restart checks saved progress across Shard Start in memory. Use the Native protocol tier
for process and disk recovery. See the [recording format and comparison rules](../tests/native-replay/README.md).

### Reads of the native rules

`scripts/native-replay reads` counts what the native rules read, without a comparison and without WASM. It
counts all lookups and rows, and which of them the Host serves. The other lookups stay in the memory of the
rules. It plays two scenes:

- **A crowd** of 80 Characters and 200 creatures in one place: the mean of 20 creature rounds and of 1,520
  moves. One more read for each neighbour shows here.
- **Single actions:** a creature round, a world entry, a move, a melee round, a spell cast, a spell hit, a
  kill by a party of 2 and of 5, and a change of the loot rule in a raid of 5 and of 40. Two more lookups in
  a move are over its limit. The check also limits what the larger party and the larger raid add.

It fails above a limit in [`reads.json`](../tests/native-replay/cases/reads.json) and prints every count by
table. The clock is fixed, so the same rules count the same on every machine. A count is no time: measure a
change before you call it faster. The clock also seeds the random draws. So a rule that draws in another
order can move a creature round, a melee round or a hit by a few percent without a new read.

When the count fails, find the new read first: compare the tables with those of the last run on
`native-rules`. Raise a limit only when the rule needs that read, and name the rule and the old and new count
in the pull request. The failure prints the lines to put into `reads.json`, with limits 2% above the counts.
Lower the limit in a change that saves reads.

## Native protocol tier

`.github/workflows/native-host.yml` builds the pinned SpacetimeDB Host extension, then runs the real
Module through WoW TCP connections. These checks own temporary standalone processes and data
directories. They do not use an existing Realm. Run the failing step from the workflow. A local run
builds the Host with `python3 native-host/prepare-host.py --checkout .lyracore/native-host/SpacetimeDB --build`
and the Module as the workflow's `module` job does, then runs
`python3 native-host/check.py --host <binary> [CHECK...]`.

The Host build uses link-time optimisation. While you edit Host code, set
`CARGO_PROFILE_RELEASE_LTO=false` for a faster rebuild. Do not measure performance on that Host.

`check.py` runs named checks. Without names it runs every shared check on one seeded Disposable
Host; `--list` prints the names. Checks run in the order of the registry, not the order of the
names. After each shared check, the runner ends its World Sessions, deletes the Characters it
created and writes back the rows the check recorded with `host.restore()`. Creatures that a check
spawns stay in the world. The shared checks must pass in the registry order, in the reverse order
and one at a time. Checks that are not shared (`reload`, `retention`, `volatile-tables`,
`shard-start`, `shard-stop`, `split-shard-stop`, `crash`, `recovery`, `admission-wait`,
`connections`, `split-crowd`, `slow-readers`, `restart`, `accept-recovery`, `client-limits`,
`address-limits` and the Shard checks) get their own Host; the workflow groups them.

`python3 native-host/full_disk.py --host <binary>` runs a Disposable Host on a volume of 1 GiB and fills
it. It needs Linux with user namespaces and no root access. The workflow does not run it.

Each Disposable Host compiles the Module on its first publish unless it shares a compile cache. Set
`LYRACORE_CHECK_WASM_CACHE` to an empty directory and run `check.py --warm-cache` once; every later
Host of the run then takes the compiled code from it, as the workflow does. A development Host (`reload`,
`retention`) and the Hosts of `shard-stop` and `split-shard-stop`, which delete the cache to stop the Host
while it compiles, pass `own_cache` or `dev` and keep an empty cache of their own. Use a new directory for
each run.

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

#### Database reads per move and creature round

`native-host/unit_bench.py --host <binary> --check-reads` puts 80 Characters and 200 creatures in one place.
The check counts index lookups and rows read per creature round while the Characters stand still. To estimate
the cost of a move, it subtracts that cost for each round in the movement window and divides the remaining
reads by the number of moves. The estimate varies with the work that the creatures do during movement. The
Native Host workflow runs this check alone.

When the check fails, find the new read first. Raise a limit only when the rule needs that read, and name
the rule and the old and new count in the pull request. Lower the limit in a change that saves reads.
Set each limit in the `crowd` section of [`native-host/read-limits.json`](../native-host/read-limits.json)
3% to 5% above the highest count of three runs. One extra lookup per move fits in this margin.
The separate check below measures individual calls.

#### Reads in one reducer call

The Native Host workflow also runs synthetic actions with a fixed Module clock. To reproduce it
with the same fixture Module, use a fresh checkout for the benchmark Host.

```sh
bench=.lyracore/bench/SpacetimeDB
python3 native-host/prepare-host.py --checkout "$bench"
git -C "$bench" apply "$PWD/native-host/bench/reads.patch"
python3 native-host/prepare-host.py --checkout "$bench" --build
python3 native-host/unit_bench.py --host "$bench/target/release/spacetimedb-standalone" --check-lookups
```

Each table in `operations` records lookups, empty or repeated lookups counted once, and rows returned.
Lookups include scans and counts. A repeat asks the same index and key or bounds, scans the same
table or counts it again, with an unchanged answer in that call. The limit is 2% above each sum,
rounded down. Party kills and raid loot changes also limit the increase from the smaller Group.
After a saving, replace `--check-lookups` with `--update-lookups` and review the new counts in
`read-limits.json` before committing them. Explain any increase in the pull request.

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

A scenario and the code that passes it come from different people or agents. In a batch, whoever
dispatches the work assigns both roles. The scenario author records the scenario in a harness PR. The
implementer's core PR names the Behavior, and links that harness PR if one exists. An implementer reports
suspected scenario defects to the author. A pull request from a fork needs no new scenario. Implementation work never edits the scenario, Golden Trace or
Equivalence Rules to obtain a pass.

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
| Client limits | Add `client-limits` and `address-limits` | Response times of a normal client beside one that floods, and the connections that one address may hold |
| World Sessions | Add `connections` and `split-crowd` | 50 clients entering at once, on one Shard and on a split Realm, and the end of a World Session whose client went silent |
| Crash recovery | Add `recovery` | Restart with durable Character and inventory state, connection cleanup and fresh AOI |
| Slow readers | Add `slow-readers` | A blocked output connection closes while another client stays responsive |
| Movement load | `native-host/load.py` | Throughput, latency and final observer positions for the stated fixture |
| Unit cost | `native-host/unit_bench.py` | Reducer time, rows and index entries written, commit log growth and Host CPU per phase ([ADR 0012](./adr/0012-narrow-unit-rows.md) §2) |
| Database reads | `native-host/unit_bench.py --host <binary> --check-reads` | Index lookups and rows read by one move in a crowd and by one creature round stay under their limits |
| Reducer reads | `native-host/unit_bench.py --host <binary> --check-lookups` | Limits reads by creature rounds, world entry, movement, melee, spell casts and hits, party kills and raid changes |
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
