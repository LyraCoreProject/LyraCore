# Feature Ledger

Each `features/<system>/<behavior>.toml` describes one Behavior's 1.12.1 scope and evidence
requirements. `lyracore-conformance` loads all entries together and refuses invalid ones.
[ADR 0005](../docs/adr/0005-1-12-conformance.md) defines repository ownership and verification tiers.
Use [climb-conformance](../.claude/skills/climb-conformance/SKILL.md) for the separate implementation
and scenario-author loops.

```bash
cargo test -p lyracore-conformance -- --nocapture
cargo test -p lyracore-protocol --example benilla_inventory
cargo run -p lyracore-protocol --example benilla_inventory
```

The first command checks every ledger file and its scenario references. The second checks retained
Rust tests, including Tier 1 macro declarations, and plain Python `unittest.TestCase` methods.
The inventory uses Python 3 to parse Python source without importing it. It records source
presence and never runs the named evidence tests.

The [0.1 release ledger](reports/0.1-release-ledger.md) lists candidate fixes and outstanding
checks. The [20 December review](reports/2026-12-20-ledger.md) records earlier findings
and evidence counts by system.

## Schema version 1

The fields are the serde structs in `conformance/src/schema.rs`; they refuse unknown fields. Only
`known_gaps` and `scope_verification` are optional.

- `scope_verification` is `stock_client_use_unverified` when every request in the Behavior still
  needs a stock-client-use check; otherwise it defaults to `established`.
- `known_gaps` record observed defects or open stock-client questions. Paths under `importer/`
  identify Data Gaps; other paths identify behavior gaps. A gap neither excuses a difference nor
  changes comparator tags, pass counts or freshness. An open stock-client question also sets
  `needs_real_client = true`.
- A known gap's id is the Behavior id, a hyphen, and the first 8 lowercase hexadecimal digits of the
  SHA-256 of its UTF-8 `description`. Editing a description changes its id. A core gap without
  `needs_real_client` is a task an outside contributor can claim
  ([`CONTRIBUTING.md`](../CONTRIBUTING.md#picking-a-task)).
- A required rung is an obligation, not a result. The `tests` array names Rust source evidence from
  the first three rungs (`unit`, `codec`, `durable_module`). Harness scenarios supply tier 1 and
  audit evidence.
- `[real_client]` starts with `status = "unverified"`. Write `status = "verified"` with `date`, `checked_by`
  and `evidence` when one of these checks has passed:
  - A person checked the Behavior in a build-5875 client.
  - A script checked the whole scope in an unchanged build-5875 client, with the same steps on the
    Reference Server and on LyraCore. `evidence` names the script, the full LyraCore commit and the report.
    The report gives the steps, both server versions, the number of runs and the review.
  - The code of the build-5875 client shows that it never sends the requests of the Behavior.

  Before a script verifies an entry, a person or an agent that wrote neither the script nor the LyraCore
  code under test reviews the script. The reviewer names, for each part of the scope, the step that fails
  when LyraCore is wrong. An entry with an uncovered part stays `unverified`.

  A run in Benilla leaves this table alone, and so does a script that covers only part of the scope.
  Benilla shows that LyraCore still works. Only the original client shows what 1.12.1 does. Audits
  never update this table. Repeat the check when the Behavior's packets change.
- A missing implementation is a gap, not a Deliberate Deviation. That field records a result
  LyraCore has chosen to keep different.

### Data-dependent fields

The scenario author declares data-dependent fields in the harness scenario's `[[rules.data_fields]]`.
The scenario hash covers them. The comparator emits tagged records for changed data values and
keeps presence, shape, identity, ordering and timing failures as rule records. Core never declares
or reclassifies data fields. Known gaps cannot change a tag or excuse a failure.


## Migration and source evidence

The vmangos references name reviewed functions at one full commit. They point to sources, and
contain no copied implementation or world data. A dispatch entry marked unhandled in vmangos uses
`BuildOpcodeList` as its source reference because it has no handler.

The build-5875 request inventory is `client-requests-5875.tsv`, transcribed from the pinned
[vmangos opcode table](https://github.com/vmangos/core/blob/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/game/Server/Protocol/Opcodes_1_12_1.h).
`tests/opcode_coverage.rs` pins its hash, so a removed row fails even if its Behavior claim is
removed too. It also requires every row to be claimed by a Behavior or listed in
`opcodes-out-of-scope.toml` (never both), and every `ClientOpcodeMessage` variant to match the
inventory. Out-of-scope entries need a cited administrator gate.
System Behaviors keep requests with uncertain stock-client use in the denominator and record the
dispatch result and open question in `known_gaps`.

Maintain the Behavior TOML files, inventory and scope decisions by hand. New entries can leave
`replies` empty until a scenario author checks the packets returned by the Reference Server.

## Scenario catalogue and tier 1

`wire_client::catalogue` embeds the scenarios and Golden Traces at the revision in
`.wire-harness-rev`. The `harness_pin` Architecture Test (`tests/harness_pin.rs`) keeps the
workspace pin, `dev smoke` and every consumer on that one revision, and refuses Cargo or `.cargo`
overrides of `wire-client`. No local harness checkout is read and no catalogue check can skip.

Every scenario reference must exist in that catalogue and name the Behavior that lists it. The
catalogue can hold scenarios no Behavior lists, new from a pin bump or delisted. The scoreboard
summary names them; the Conformance Audit compares only listed scenarios, and a stored audit is
checked only against the catalogue, so a later listing reads as `not run` there until the next audit.

A scenario has a tier 1 test when a line of `module/tests/conformance/tier1.rs` starts with
`fn <scenario>_matches_its_golden_trace(`; those lines are the one list of tested scenarios. A
listed scenario without one is unmeasured: it has no Tier 1 baseline entry, pin bumps and baseline
regeneration skip it, and the scoreboard shows its Behavior's tier 1 state as `unmeasured`, never a
pass. A Behavior is done only with no unmeasured scenario.

The pin moves only through the [automated pin proposal](#automated-harness-pin-proposals), or through
a PR that also runs every tier 1 test and regenerates the Tier 1 baseline: each entry records the
harness revision it was measured at, and the tier 1 tests refuse an entry from another revision. A
scenario batch therefore lands as a harness PR, then the automated pin proposal, then a ledger-only
core PR. That core PR changes only Feature Ledger TOMLs (`scenarios` and `known_gaps`), never
`.wire-harness-rev`, `Cargo.lock` or the baseline. The implementation batch adds each tier 1 test and
its baseline entry.

Run tier 1 with the disposable Shard commands in [testing](../docs/testing.md#conformance).
The tier 1 runner supports schema 3 single-Character scenarios and schema 4 named-Character
scenarios. Schema 4 uses one fixture connection and Account per Character. All connections share
the same virtual clock with a fixed starting timestamp, and each receives only packets addressed to it.
Reconnecting a Character keeps its GUID.

The committed `tier1-baseline.json` holds the sorted rule and data signature sets for every
scenario with a tier 1 test, and for no other. Each entry names a catalogue scenario and its
Behavior. `tests/ratchet.rs` checks both, and the scoreboard reads the measured scenarios from
these entries. A signature is the rule, receiving Character when named, checkpoint, stream,
opcode and field path. It holds no reason or packet values. The durable test requires exact set
equality, including when a difference disappears. After one scenario changes,
use `./conformance/baseline <scenario>`. It runs only that scenario's tier 1 test and replaces or
adds its entry; other entries stay byte-identical. To regenerate every entry, run all tier 1 tests,
then `./conformance/baseline`.
Review the changed signatures with the behavior change. This baseline does not change comparator
tags, scoreboard pass/fail or the Conformance Audit.

### Pull request signature ratchet

The `Conformance ratchet` job (`.github/workflows/conformance-ratchet.yml`) compares the PR's Tier 1
baseline with its merge base. For a scenario with unchanged `scenario_sha256` and
`harness_revision`, any added rule signature fails, even if another signature was removed.
New scenarios and changed scenario hashes or harness revisions are new measurements and pass.
A removed scenario entry (an unwired tier 1 test) drops its recorded signatures, so it fails like an
added signature.

A maintainer can apply the PR label `conformance-accept-signature` to accept a deliberate addition
or removal. Keep its reason and the changed signatures or scenarios in the PR.

### Global tier 1 properties

Every tier 1 run checks each recipient's candidate update stream. A property violation fails the
tier 1 test and `./conformance/run` even when the Golden Trace signatures still match the baseline.
The four properties are the modules in `conformance/support/properties/`; each states its rule in
its module docs.

- `client_view_consistency` checks incremental updates against a fresh full projection. It does not
  establish that the projection matches 1.12.1; the Golden Trace comparison does that. Set
  `LYRACORE_CONFORMANCE_FULL_PROJECTION=1` on `./conformance/run <scenario>` to rebuild and compare
  every projection when you suspect the projection cache.
- `private_fields_stay_private` checks update masks against vmangos's 1.12.1 update-field flags.
  The Module does not implement vmangos's Empathy aura or debug target-info cheat, so neither grants
  special-info visibility in tier 1.
- `create_kind_matches_freshness` takes freshness from the world-entry fact the fixture records, never
  from the CREATE encoder.
- `buyback_item_integrity` compares consecutive full projections at reducer boundaries. It does not
  prove copper conservation or complete wire fidelity.

The projection reducer and its private tables exist only with `conformance_test_fixture`.
`native_debug_gate` checks that a build with only `debug_reducers` exports none of them. To add a
property after a review finds a broken invariant, add one named module, a hand-built violating
stream test, and a scratch reversal of the historical fix that makes a tier 1 run fail. Keep
property failures separate from Golden Trace differences and the Tier 1 baseline.

### Automated harness pin proposals

A daily core workflow (`.github/workflows/harness-pin-bump.yml`, also `workflow_dispatch`) compares
the newest harness `v0.2.0-conformance.N` tag with `.wire-harness-rev`. When the tag is newer, it
regenerates the pin, `Cargo.lock` and the Tier 1 baseline, and opens or updates the single
`ci/auto-harness-pin` PR. It never merges. Signature changes add the `ready-for-human` label.
Comparisons run without a credential; a separate runner holds `HARNESS_PIN_TOKEN`.

The proposal measures only scenarios with a tier 1 test. It also lands catalogue scenarios that no
Behavior lists yet; a later ledger-only core PR lists them, unmeasured.
`HARNESS_PIN_TOKEN` is a fine-grained personal access token scoped only to this repository, with
Contents and Pull requests read and write. A PR opened with the default `GITHUB_TOKEN` can leave its
checks waiting for approval; the token lets them run.

### Run one scenario

From the repo root, run `./conformance/run taxi_single_hop` or
`./conformance/run taxi_single_hop --json`. The command runs only that scenario's tier 1 durable
test through a disposable Shard and prints differences grouped by signature. `Golden Trace` reports
the comparator's rule result; `Tier 1 baseline` reports exact signature and provenance equality.
Exit code 0 means the run completed, all properties passed, and the Tier 1 baseline matches.
Code 1 means the baseline differs or a property fails. Code 2 means `cargo` cannot start or the
test produces no completed comparison. Taxi can exit 0 while its known rule differences remain
visible. `--json` fields are in `conformance/run`.

The runner prepares the scenario's Character through debug reducers, then runs the
harness's `Transport` over the buffered Operator connection. Transport Loss, an unexpected close, a
cipher transition or unsupported delayed Host delivery fails the test. At one deadline, the virtual
clock orders events by table kind and then row id. SpacetimeDB does not guarantee that order in
live play.

The schema-3 runner records world-entry packets in the opening phase. The harness excludes opening
observations from comparison. Core never filters packets during the scenario or changes its
Equivalence Rules.

The test writes `.lyracore/conformance/tier1.json`, which the scoreboard consumes. It removes the
scenario's previous result before setup, so a setup failure leaves no old pass. The comparator marks
a Behavior as nonconforming when it finds rule records; the baseline check fails when either
signature set changes, regardless of that result. No packet text enters this result.

## Pull request evidence

`./conformance/evidence` proves a change on the contributor's machine and prints one evidence
document. A pull request check reads that document, so its format is a contract
(`conformance/evidence_format.py`).

```bash
./conformance/evidence --test lyracore-module lib spell::tests::frostbolt_slows_on_impact \
  --features debug_reducers --scenario bank_slot_purchase
./conformance/evidence --test lyracore-module weather weather_changes_with_the_season --pr 1400
```

`--test PACKAGE TARGET NAME` names one test by its full libtest path; `--scenario` names a tier 1
scenario. `--base` defaults to `origin/main`; a fork names its upstream remote. The command refuses a
dirty working tree.

Each test first runs at the head. It then runs at the merge-base with the pull request's test files
applied: every changed path under a `tests` directory and every changed `tests.rs` or `*_tests.rs`.
A test whose function name is defined in a changed non-test `.rs` file of its package is not shown,
and the merge-base run is skipped, because its file would carry the fix too. A test is shown when it
fails or does not compile at the merge-base and passes at the head. `did_not_compile` covers the
whole target: another applied test file can be the one that needs new code.

Every cargo command and scenario run starts in its own process group, and the launcher stops every
process left in that group, including a SpacetimeDB standalone a durable fixture leaves behind.
The merge-base run uses a persistent worktree under `$HOME/.cache/lyracore-scratch/evidence/<repository>/`
(or `LYRACORE_EVIDENCE_SCRATCH`). It appears in `git worktree list`; delete the directory and run
`git worktree prune` to remove it.

Exit code 0 means every test is shown and every scenario exited 0. Code 1 means the document was
printed with at least one test not shown or one scenario not at 0. Code 2 means setup failed and no
document is printed. `--pr NUMBER` also writes the document into that pull request's description.

The scenario `signature_digest` is a SHA-256 over the scenario hash, harness revision and the sorted
rule and data signatures. When the run matched the Tier 1 baseline, it equals
`baseline_signature_digest(baseline, scenario)` for the head. `evidence_format.py` defines the
digest and the document schema, and rejects unknown and missing fields.

## Contribution check

The `Contribution check` workflow judges a pull request whose author cannot write to this
repository. For an author who can, and for a pull request that changes only Markdown, it reports
"not applicable" and passes. A maintainer can run it by hand with a pull request number.

A pull request that changes no Rust file outside `native-host/` needs no evidence, because the
evidence command has no test to run for it. The check passes and names the slow lane.

The check fails when the description has no evidence section, a malformed one or more than one;
when the evidence `head` or `merge_base` is wrong; when a test does not pass at the head; or when a
scenario did not exit 0 or its `signature_digest` differs from the head's `tier1-baseline.json`.
Each failure says what to run.

When nothing fails, the check names a review lane. The lane is advice to reviewers during the
pilot; nothing merges automatically. The reasons for the slow lane are in
`conformance/check_contribution.py`. Its maintainer-only paths are `MAINTAINER_ONLY_PATHS` there;
`features/`, `tier1-baseline.json` and `support/properties/` stay open, because a fix changes them.

The workflow uses `pull_request_target`, runs only code from the base commit, and never checks out,
imports or runs pull request content.

## White melee roll rates

`white_melee_outcomes` follows [ADR 0007](../docs/adr/0007-statistical-roll-conformance.md).
Its expected probabilities are independently derived from pinned vmangos attack-table source;
its small Golden Trace checks that derivation in practice. It is a scoped exception to the
recordings-only rate authority, and cannot establish attack cadence or all melee parity.
The [measurement report](reports/2026-11-05-white-melee.md) records the counts. A held category
signature cannot detect further worsening within that category.

## Direct-damage spell roll rates

`spell_direct_damage_outcomes` extends [ADR 0007](../docs/adr/0007-statistical-roll-conformance.md).
The [measurement report](reports/2026-11-05-spell-rolls.md) explains why a partial sample
cannot establish parity.

## Taxi data

`taxi_single_hop` uses the harness's money, known-flight-node and creature Fixture Verbs. The
Operator transport calls the same debug reducers as the wire adapter. `debug_learn_taxi_node`
requires the Operator, an existing Character and a storage id in `game_taxi_node`. Imported storage
ids equal client node ids. Learning is idempotent and sends no packets or flight requests.

The tier 1 test installs the hand-written fixture in `conformance/support/taxi_route.rs`. The node
and route numbers were checked against build-5875 `TaxiNodes.dbc`, `TaxiPath.dbc` and
`TaxiPathNode.dbc`; node text is fixture-authored. The test
`route_fixture_matches_every_recorded_route_point_and_mount` checks every serialized spline
destination. The trace omits DBC vertex 0 from its destinations; destination node 4 uses the vmangos
`taxi_nodes` coordinates the importer reads, which match the Reference Server's landing correction.

The base scenario also places fixture creature 990002 near the route with aggro range 80 and
hostile faction template 14. The creature is outside takeoff and landing range and the passenger
stays in its range for only five seconds, so the Golden Trace still requires no passenger combat.
Observer and reconnect scenarios retain their original sparse worlds.

The fixture's area ids (1519 Stormwind City, 12 Elwynn Forest, 40 Westfall) come from build-5875
`AreaTable.dbc`. The area bits and the flat terrain cells are fixture values. The hand-chosen
boundary cells `(785,498)` for Elwynn and `(812,489)` for Westfall make the weather and world-state
changes land where the Golden Trace records them. This is a small route-only area map, not a claim
about the full zone borders.

```bash
cargo test -p lyracore-module --test native_conformance taxi_single_hop -- --ignored --nocapture
```

This command needs no imported data and starts its own disposable Shard. Known gaps never excuse a
difference or supply a passing result.

`two_character_visibility` uses the same Stormwind area row and flat terrain cell `(777,497)`
as the taxi fixture. Its starting outfits use synthetic item templates, so remaining field
differences stay in the measured baseline.

## Scoreboard

From the repo root:

```bash
./conformance/scoreboard
./conformance/scoreboard --json
./conformance/scoreboard --summary
cargo test -p lyracore-conformance --example scoreboard
```

The script runs the Rust example `scoreboard` (`conformance/examples/scoreboard.rs` and
`scoreboard/*.rs`). It reads the Feature Ledger and prints system totals and a row for each
Behavior. Tier 1, Conformance Audit and real-client checks have separate columns. It does not infer
a pass from a test declaration or claim overall completion from these columns.

`Module durable tests` publishes the `conformance-scoreboard-<commit>` artifact on each push to
`main`. CI never commits this evidence.

`--summary` prints the short summary CI uses, including the committed [breadth](#breadth) numbers,
marked stale when they were measured at another harness revision. Low counts do not fail the
scoreboard; invalid inputs do. A pass total of zero alone does not mean measured failure: check `evidence` and `states`.
`absent` means no report; `not_run` means a Behavior lacks complete evidence; `unmeasured` (tier 1
only) means a listed scenario has no tier 1 test. An `unmeasured` implementer item names that
scenario in `next_command` and asks for its tier 1 test as a prerequisite.

The open-work list gives each entry a kind and a `next_command`. Within each group it sorts by
descending number of other Behaviors that directly depend on the entry, then descending measured
rule-signature count, then descending number of distinct claimed request opcodes, then ascending
Behavior id. Data Gaps never increase scenario or implementer priority. Dependency edits change the
ranking and receive review as such in their PRs. The formula uses no assigned priority.

An implementer whose tier 1 result passes but whose audit reports differences reproduces them with
`./conformance/audit --scenario <id> --check`. An audit-only difference usually also means the tier 1
fixture misses something; a scenario author can fix that fixture. After an improvement, run
`./conformance/baseline <scenario>`, then review the changed signatures. Evidence refresh items use
the command the scoreboard prints, which has an unused report name; audit history is append-only.

The default tier 1 input is `.lyracore/conformance/tier1.json`. The latest audit is the JSON report
under `conformance/reports/` with the greatest `recorded_at_unix_ms`, so those JSON files are live
inputs. To select inputs explicitly:

```bash
./conformance/scoreboard --tier1 /path/to/tier1.json --audit /path/to/audit.json
```

A changed core, harness revision or scenario hash shows `stale`. A descendant core commit that
changes only `conformance/reports/` remains current. Any rule difference, including a counted
Deliberate Deviation, or any tier 1 property violation prevents a pass. A matching run made with
uncommitted changes shows `unverified (dirty tree)` and contributes no pass to system totals.
Real-client cells come only from the ledger, never from a report.

Counts use unique opcode values; the denominator is every row of `client-requests-5875.tsv`.
Neither opcode claims nor the unavailable count (from `module/src/native/unavailable.rs`) prove
conformance.

### Result schema version 2

Both tiers retain the complete harness `Comparison`. The serde structs are in
`conformance/examples/scoreboard/evidence.rs`. Each record requires the comparator's
`classification` tag, `rule` or `data`; summary counts never supply it. Version 1 results lack tags
and must be rerun. Property violations have their own nonpassing state and do not enter signature
counts.

The scoreboard recomputes the LyraCore comparison by replaying its scrubbed candidates in
`<date>.traces/` against the pinned catalogue. Every stored LyraCore difference must equal the
recomputed record. Reference Server candidates remain in scratch; core retains their SHA-256 and
reference-stability comparison only. The scoreboard also verifies that the Markdown report equals
its JSON rendering, so each report `.md` is data, not prose to edit.
The `committed_audit_report_replays` test checks report integrity, not whether every audited
Behavior conforms.

At the pinned harness revision, the candidate header has no slot for the core commit and binary
hashes, so the report binding cannot prove that a relabeled Golden Trace came from LyraCore. A pass
is corroborated by the durable tier-1 check, which recomputes LyraCore's behavior in CI.

`audit.previous_report` is the newest earlier `conformance_audit` report in `conformance/reports/`.
Each Behavior's `changes` is null when the harness revision or any scenario hash differs from it.
Older reports receive structure checks; the newest report receives current ledger checks, so a
Behavior rename cannot invalidate old reports.

### Data coverage

`summary.data_coverage` reports ledger gap totals (`behavior` and `data_import`) and, per system,
the gap counts by source path.

## Conformance Audit

Before a full audit, rehearse every catalogue scenario on both servers:

```bash
./conformance/audit --rehearse --client-data /path/to/client/Data
```

Rehearsal never starts or falls back to a fresh world import. It requires an imported-world snapshot
that matches both source tiers. If none exists, run one scenario with `--check --strict-world` to seal
a matching snapshot first. It writes no audit report.

Run one scenario while climbing a Behavior:

```bash
./conformance/audit --scenario taxi_single_hop --check --client-data /path/to/client/Data
./conformance/audit --scenario taxi_single_hop --check --json --client-data /path/to/client/Data
./conformance/audit --scenario taxi_single_hop --check --agreement --json --client-data /path/to/client/Data
```

The local check captures the scenario on both servers and compares each candidate with its Golden
Trace. Its `baseline` field compares rule and data signatures with the newest committed full audit
report. Exit 0 means those signatures match and the Reference Server matches its Golden Trace. Exit 1
means signatures differ, or the latest full report has no entry for the scenario. Exit 2 means setup
or capture failed. The check writes no report or committed trace. Flags and phase timings are in
`conformance/audit.py`.

`--agreement` also runs the scenario in tier 1. A `tier1_only` signature points to a likely fixture
artefact; an `audit_only` signature points to a fixture blind spot.

The first check imports the pinned vmangos world and seals it as a snapshot under
`$HOME/.cache/lyracore/conformance-worlds/<key>/`. The key covers Tier A of the import contract
below, the vmangos database pin, the client Data bytes, the CLI pin and the snapshot format version.
Tier B gameplay edits reuse the snapshot, and the check reports the drift as `world_origin`
(`snapshot_gameplay_drift`). `--strict-world` also requires matching Tier B sources.
`--require-snapshot` forbids a missing or incompatible snapshot and the cold fallback. Full audits
always import a fresh world in that invocation and never reuse an earlier import. Equivalence
between upgraded and freshly imported worlds is not claimed. Do not edit a sealed snapshot.

A check can reuse a snapshot after adding ordinary private tables. New public or event tables and
changes to existing table columns, including defaulted end-appended columns, take the cold path. A
successful SpacetimeDB migration alone does not establish that a column default needs no backfill;
see [danger zones](../docs/danger-zones.md#1-do-not-touch-traps).

Each check owns its scratch directory under `$HOME/.cache/lyracore-scratch/m5c/` (or
`LYRACORE_AUDIT_SCRATCH`); a concurrent check using that directory fails. An interrupted import
requires inspection before cleanup. `./conformance/audit --stop` restores the Reference Server,
stops owned services and removes the active worktree; it retains the sealed snapshots and build
output. A failed reference comparison prints its scrubbed differences before exit 2 and keeps both
comparisons under `$HOME/.cache/lyracore/conformance-worlds/diagnostics/`; these do not count as a
completed audit.

### Import contract

This is a base-world audit. It imports the vmangos world and client data; it applies no Package
Deltas. The snapshot has two source tiers:

- **Tier A**, `IMPORT_CONTRACT` in `audit.py`, changes the snapshot key and requires a cold import.
  Put new data files in Tier A.
- **Tier B** is every remaining Rust source under `module/src`. It is deliberately a superset of
  the import call graph. A local `--check` reuses the snapshot after Tier B changes, reports
  `snapshot_gameplay_drift` and lists the changed files in `changed_gameplay_files`.

This distinction preserves the world-building callbacks. `seed::init` and the importer reducers reach
creature spawning, the EventAI engine, movement, combat and Native Host spell notices, and
`importer/scripts/import-world.sh` then calls `debug_repair_after_publish`. Tier B changes mean the restored world can differ from a fresh import. Mixed
files that both build the world and run gameplay stay in Tier A in full.

`tests/import_contract.rs` fails when a compiled Module source belongs to neither tier, or when a
table definition named by importer SQL or Package Delta code, or a literal `include!`, is outside
Tier A. Review the Tier A classification when an import or initialization helper gains a dependency.

Use `--strict-world` with `--scenario ID --check` to require matching Tier B fingerprints too. A
Tier B change then requires a cold import. Full audits remain required evidence for the freshly
built world. `world_origin: snapshot` means both source tiers match; it does not turn a local check
into a full audit.

Prepare the pinned Reference Server once with the harness's
[setup instructions](https://github.com/LyraCoreProject/wire-harness/blob/a4b85e96229435959c39dfdfbd832b612f679e45/adapters/vmangos/README.md).
Stop it before a full audit. The full runner requires a clean core working tree and free Reference
Server ports 13724 and 18085, and loopback ports 3000, 3724 and 8085.
Pass the client Data path directly, or set it with `./lyracore config set client-data PATH`.
The wrapper runs the audit under `newgrp docker`. The report name defaults to today's date.

The current CLI pin has not had its isolation review, so audits and scenario checks stop with an
error until `REVIEWED_CLI_REVISION` in `conformance/audit.py` is updated.

```bash
./conformance/audit --client-data /path/to/client/Data
./conformance/scoreboard
```

The command creates a disposable Git worktree under `$HOME/.cache/lyracore-scratch/m5c/`, manages
its own Realm through `lyracore dev`, imports the `alliance-single` profile, and runs both servers
through every catalogue scenario. It refuses a changed CLI pin until the isolation contract has been
reviewed. The taxi scenario uses flight-master entry 523 because an imported entry 352 in the same
cell could be mistaken for its fixture spawn during setup. Neither core command reads scenarios or
Golden Traces from a harness checkout.

The command writes `conformance/reports/<date>.md`, `<date>.json` and `<date>.traces/`. Audit
history is append-only: each run needs a new date or suffix, such as `2026-10-28-c6`. Never
delete the `.json` of a run: the next run is compared with it. Its `.md` and `.traces/` may go once
`.wire-harness-rev` names another revision, because git history keeps them. Rule
differences are audit findings and do not make the command fail; missing captures, infrastructure
errors and invalid evidence do. No scenario is skipped, including taxi. Real-client fields,
Equivalence Rules and Deliberate Deviations are untouched.

Reports contain only provenance, counts, signatures and scrubbed difference values. Never commit a
Reference Server candidate; Golden Traces belong in the harness. Commit the implementation before
capturing a report for current evidence, then commit only the report and its candidates. Dirty
captures remain unverified.

## Source and Behavior coverage

The [source-first review](reports/2026-12-12-source-review.md) starts from the pinned vmangos
tree. It records the review scope, remaining uncertainties and the difference between a
source finding and a measured result.

The [source inventory](reports/source-coverage.md) checks the request list against the pinned
vmangos dispatcher and indexes literal script registrations, World Source bindings and C++
file references. The optional TSV lists individual rows for follow-up. A missing name can
already have a broader Ledger gap. Check the owning Behavior before adding a finding.

The [Behavior matrix](reports/behavior-coverage.md) links to examples of successful and refused
requests, interactions, state changes, reconnects and multiplayer observations. Unknown cells
are recording or classification questions. Only a comparison against LyraCore measures parity.

Regenerate after changing the corresponding source pins, Ledger references or recording links.
Use a clean vmangos checkout at the commit in the inventory and a wire-harness checkout
containing the pinned Git revision. Both commands read local files.

```bash
python3 conformance/source_coverage.py --source /path/to/core --vmangos /path/to/mangos.sqlite \
  --details "$HOME/.cache/lyracore-scratch/source.tsv" > conformance/reports/source-coverage.md
python3 conformance/behavior_coverage.py --harness /path/to/wire-harness
```

## Opcode coverage

The coverage rules are in [Migration and source evidence](#migration-and-source-evidence).
The scanner uses `cargo metadata --locked`, which can download missing workspace dependency
sources on a fresh checkout.

## Breadth

A scenario walks a few paths of its Behavior; breadth measures how much of the World Source's
content the Golden Traces exercise. `conformance/breadth.py` writes the ranked report
[`breadth.md`](breadth.md) and the summary `breadth/summary.json`, which the scoreboard prints:

```bash
python3 conformance/breadth.py [--vmangos /path/to/mangos.sqlite] [--traces /path/to/traces]
```

It finds the World Source as `spell_counts.py` does and the Golden Traces in Cargo's checkout of
`.wire-harness-rev` (`cargo fetch` places it). A second run writes the same files. Rerun it and
commit the result after a pin bump, a change to the handled kinds or a World Source change.

- The **dimensions** measure spell effects, auras, targets, quests, equipment, GameObjects,
  gossip, AI events, database script commands, conditions, creature movement, world events,
  loot sources and generation rules, item charges, enchantments, profession training, proc triggers and combat outcomes.
  The report defines the weight and packet evidence for each one. Combat outcomes have equal
  weight. Observing an outcome does not establish its probability. A kind with no recognized
  witness remains uncovered even when its handler exists.
- Each **kind** is weighted by how much content uses it. A kind is **covered** when a Golden Trace
  exercises it; `breadth.md` states how the traces are read.
- A kind is **handled** when the Module has a code path for it, by the rule in the report header.
  Each unhandled kind has one known gap in the Behavior that owns it, with its vmangos handler.
  Uncovered kinds get no Behavior of their own.
- `breadth/blocked.toml` alone can leave a kind out, with a reason, as for a blocked Behavior.

**1.12 parity** means every Behavior is done (a scenario, a clean tier 1 result and no open core
gap) and every dimension covers at least 95% of its weight.

### Random outcomes that still need packet evidence

- **Combat outcomes.** At harness revision `d11583b51`, the two
  [roll diagnostics](../docs/adr/0007-statistical-roll-conformance.md) count 243 white misses
  and 434 full spell resists across levels 60 and 63. Their blocks retain counts without
  the individual outcome packets. [The combat measure](combat_breadth.py) excludes roll
  diagnostics. A packet witness needs the attacker, target and outcome together.
- **Spell procs.** For Improved Aspect of the Hawk, the missing evidence is a ranged attack
  or ability followed by Quick Shots (6150) on the shooter. Auto Shot and Arcane Shot
  exercise different trigger kinds. [The proc measure](proc_breadth.py) requires an observed
  trigger. Learning the talent or casting Quick Shots directly gives no credit.
- **Loot rules.** At harness revision `91e5fa288`, `loot_dig_rat` records a drop from
  reference 30119 and checks the item and display together. It accepts item 5051 with
  display 7107 or item 5052 with display 6705. This establishes an equal-share drop
  without measuring its frequency. [The loot rule measure](loot_rule_breadth.py)
  still needs a drop attributable to a reference that selects a specific group.

## Trainable spells

The scoreboard counts trainable spells per class from `.import/vmangos/current.json` (or
`--vmangos /path/to/mangos.sqlite`), opened read-only. A missing snapshot prints
`Trainable spells: no data`. No vmangos rows enter git. The selection rules are in the scoreboard
source; class skill lines follow vmangos at
[`d9173eca`](https://github.com/vmangos/core/tree/d9173eca3ea08dd985c52dabbcc826898d1d0b77),
`src/game/SharedDefines.h`.

The count calls `lyracore-importer::spell_kind::supported_effect` for each effect slot, so it has no
copied mapping. Raw 5, 29 and 96 are not blanket support for Blink or Charge. This is a
kind-coverage count, not a check of parameters, targeting, quests, talents or complete spell
behavior. Dispatch is `module/src/spell/cast/targeting.rs::apply_effect`.

## Social and query data

Tier 1 seeds the social, mail, ticket, page, query and meeting stone scenarios from
`support/social_world.rs`, over the transaction world and the warrior stance Forms. Values come
from a read-only query of the World Source snapshot at database commit
`464179081673cfd240f7ffe7f0daf96bca0b5a70` (the highest patch at or below 10) or of the 1.12 client
DBCs: faction templates 1 and 12, the warrior's start buttons and the two spells on them, creature,
gameobject and item templates, page chains and meeting stone ranges. Names and page text are
fixture-authored, and fixture rows that need a key of their own use ids from 900000.

The seed moves the human warrior start to map 0, zone 0. The fixture has no area data, so the
Reference Server reports zone 0 for the Characters, in the party member stats and guild roster.

## Quest data

Tier 1 uses `support/quest_world.rs` for quests 7, 15 and 433. The numeric values were checked in
the local vmangos world snapshot at database commit `464179081673cfd240f7ffe7f0daf96bca0b5a70`,
the source used by the harness quest recordings. Quest and creature text is fixture-authored,
because Reference Server text stays out of the repository, so tier 1 records text digest
differences that the imported audit does not have. Creature health and combat values are inert
placeholders; the scenarios perform no combat. These are approved tier 1 fixtures, not imported
world data or gameplay changes.

## Transaction and spell data

Tier 1 uses `support/transaction_world.rs`, `support/character_world.rs` and
`support/spell_world.rs` for the five scenarios added by harness PRs #46–#50. Numeric values
come from the read-only SQLite snapshot at database commit
`464179081673cfd240f7ffe7f0daf96bca0b5a70`. All text is fixture-authored.

The fixture includes restock times and offer flags. `ObjectMgr::IsVendorItemValid` ignores a
limited offer with no restock time. The fixture omits the offer for item 14526 because
condition 4000 requires content patch 0, so patch 10 hides it (`Player::IsVendorItemVisible`
and `CONDITION_WOW_PATCH` at pinned source `d9173eca`). The [vendor tests](features/vendors/vendor_offers.toml)
cover conditional sales separately.

## Skill unlearning data

Tier 1 starts a dwarf warrior with `support/character_world.rs`. The Mining
fixture in `support/skill_world.rs` supplies spell 2575, its skill effect for
line 186, four ability links and the skill availability row. These rows let
`skill_unlearning` check which abilities disappear when the character drops Mining.

## Spell learning data

Tier 1 adds `support/spell_learning_world.rs` to the transaction fixture.
It supplies the dwarf hunter start, quest 6086, a trainer offer for spell 13549,
and the skill, spell and rank links used to check learning order. The fixture
uses synthetic names for the quest and spells.

## Talent learning data

Tier 1 seeds `talent_learning` from `support/trainer_world.rs`, for the warrior trainer and the level
10 warrior's stats, and from `support/talent_world.rs`. That file holds the Arms and Fury rows of the
1.12 client's TalentTab.dbc, talents 124 and 158 from Talent.dbc converted as `talent.rs` converts
them, and the spells of their ranks and Untalent Visual Effect (14867) from the World Source snapshot
named below, converted as `spell.rs` converts them.

## Corpse, interaction and spell cast data

Tier 1 seeds the scenarios of harness PRs #56–#61 from `support/corpse_world.rs`,
`support/gameobject_world.rs`, `support/gossip_world.rs`, `support/spell_cast_world.rs` and
`support/trainer_world.rs`. `support/faction_world.rs` seeds the reputation scenarios from the same
snapshot. The six unhandled-request scenarios need no seed. Every value comes from
a read-only query of the World Source snapshot at database commit
`464179081673cfd240f7ffe7f0daf96bca0b5a70` (the highest patch at or below 10, and the highest build
at or below 5875), or of the 1.12 client DBCs, converted as the importer converts it: creature
templates, level stats, displays and combat reach as `world_import_creatures.rs`, loot and items as
`world_import_loot.rs`, faction templates as `dbc_source.rs`, gossip menus, options, greetings,
conditions and NPC text as `world_import_gossip.rs` and `conditions.rs`, trainer offers as
`world_import_trainers.rs`, spell ranks as `world_import_spellmeta.rs`, skill rows as `dbc.rs` and
spell headers and effects as `spell.rs`. Fixture rows that need a key of their own use ids from
900000 (9000001 for the loot row).

The Reference Server keeps vmangos's default `GameType = 1`, a PvP Realm, so GM Island, which no
team controls, flags a Character. The corpse seed makes the Realm a PvP Realm and puts that area
under the looter, so the compared unit flags carry the PvP flag.

The corpse loot and spell cast scenarios compare the Character's own fields, so their Characters
start with the vmangos start outfit, as an import gives them: the corpse looter from
`support/character_world.rs`, and the priest and warlock from start item rows in
`support/spell_cast_world.rs`, in CharStartOutfit.dbc order with `playercreateinfo_item` counts.
Item templates come from `support/transaction_world.rs` where it has them.

Creature, gameobject and item names and NPC text are fixture-authored. Gossip option labels are
the source broadcast text, because the scenarios compare option text strictly: the packet carries
no option id, so the text is what tells two options apart. Only the first NPC text slot is a data
field, so the fixture text there is not a difference.

The seeds are smaller than an import, and each omission is inert for its scenario:

- None of these creature templates has player or NPC immunity.
- A trainer wrapper carries only its learn effect, the one row the list and the purchase read; it
  has no `game_spell` header. The taught spells carry their rank rows, SkillLineAbility rows and
  the SkillRaceClassInfo rows of their skill lines.
- The four cast spells carry the header columns the cast path reads, and no form rows, reagents
  or spell metadata.
- The gossip fixture gives trainers 914 and 5484 one offer each. The trainer fixture does the
  same for wrong-class trainers 925 and 198. `serves_pupil` requires a nonempty list before
  it checks the Character's class and selects a refusal message.

These are approved tier 1 fixtures, not imported world data or gameplay changes.

## Loot and quest scenario data

Tier 1 seeds `quest_progress` and `quest_sharing` from `support/barrens_quest_world.rs`, and adds
`support/world_loot_world.rs` to the corpse loot seed for `world_loot`. Numeric values come from
the read-only World Source snapshot at database commit
`464179081673cfd240f7ffe7f0daf96bca0b5a70` and the 1.12 client DBCs (areas, faction templates,
reputation index), converted as the importer converts them. All quest, area, creature and item names
and text are fixture-authored. Creature combat values are inert placeholders. The terrain under The
Forgotten Pools is one flat cell, so that the Character's near teleport discovers the area as it does on the
Reference Server.

## Inventory, trade and auction data

Tier 1 seeds the ammunition, item_inspection, equipment_display, item_use, bag_management,
direct_trade and auction_house scenarios from `support/inventory_world.rs`, on top of the
transaction and spell data. The numbers come from the World Source snapshot at database commit
`464179081673cfd240f7ffe7f0daf96bca0b5a70`, patch at or below 10 and build at or below 5875: the
item templates, elixir spells 2367 and 3593, and the night elf hunter's start position, items,
spells, action buttons and level stats. Names are fixture-authored, except Linen Cloth, which the
Auction House search names. Auctioneers 8670 and 8719 carry fixture health and combat values,
because no scenario fights them.

## Pet data

Tier 1 adds `support/pet_world.rs` to the transaction and Character fixtures. It uses the same
World Source snapshot and client DBCs as the [interaction fixtures](#corpse-interaction-and-spell-cast-data).
The seed follows `world_import_creatures.rs` for the Young Wolf (299), Stable Master (6749)
and totem (13838), `dbc.rs` for the CreatureFamily row, `world_import_pets.rs` for Hunter pet
level stats (entry 1) and `dbc_source.rs` for faction templates. It follows `world_import.rs`
for the dwarf Hunter's start position, CharStartOutfit.dbc items with `playercreateinfo_item`
counts and level 1 and 60 stats. It also supplies item templates missing from the transaction seed.

The wolf's family passives
(vmangos `Pet::LearnPetPassives`) are its SkillLineAbility rows learned with the skill, as `dbc.rs`
reads them, with their spell headers and no cast flags. Spell 17223 includes its five percent
base armor effect for the retrieved wolf's CREATE. The remaining passives have no effect rows.
Names are fixture-authored.

The `pet` Fixture Verb calls `debug_grant_pet`. It tames a creature of the entry three yards ahead
of the Character through the tame effect, as the Reference Server adapter's instant tame (13481)
does, deletes the tamed spawn and removes the live pet as logout does, so world entry brings it out.
