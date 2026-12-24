---
name: climb-conformance
description: For maintainers. Climb a 1.12 Behavior from ranked conformance work as an implementer, scenario author or data importer. From a fork, use contribute-fix.
metadata:
    harness: [claude, codex]
---

# Climb conformance

This is the maintainers' way through ranked work. A contributor with a fork uses [contribute-fix](../contribute-fix/SKILL.md) instead.

Take one role for one Behavior. The scenario author and the implementer are different people or agents. The core PR description names the Behavior and your role, and links its harness PR if one exists. Read the [Feature Ledger](../../../conformance/README.md) and [verification steps](../../../docs/testing.md#conformance) before changing evidence. When the scoreboard reports an unclaimed opcode, add a ledger entry before taking ranked work.

## Implementer

1. Run `./conformance/scoreboard --json`. Read `summary.tier1.evidence` and `summary.tier1.states` before interpreting pass counts; absent evidence is unmeasured. Take the first open item with `kind = "implementer"`. If it names `reproduce_with = "audit"`, check every `prerequisites` entry before running its `next_command`; hand the item to a maintainer when a prerequisite is unmet. Use the scenario its `next_command` names for tier 1 work. When its Behavior's tier 1 state is `unmeasured`, that scenario has no tier 1 test: add `fn <scenario>_matches_its_golden_trace` to `module/tests/conformance/tier1.rs`, then run `./conformance/baseline <scenario>` to add its baseline entry.
2. Run `./conformance/run <scenario>` (exit codes: [Run one scenario](../../../conformance/README.md#run-one-scenario)). Fix setup before judging the Behavior.
3. Read the Behavior's vmangos commit, path and symbol in its ledger TOML. Read that source through a GitHub raw URL. Match the Reference Server's observable result in the Module. A different implementation is fine when the result matches. Ask a maintainer to decide any proposed Deliberate Deviation.
4. Re-run `./conformance/run <scenario> --json`. When signatures change, run `./conformance/baseline <scenario>` and commit the baseline with the gameplay change. Update that Behavior's `known_gaps` to match the remaining evidence. The [PR signature ratchet](../../../conformance/README.md#pull-request-signature-ratchet) fails added rule signatures; explain any deliberate addition in the PR and leave acceptance to a maintainer. If a missing packet reveals a fixture or data difference, record the expected and actual values, source provenance and signature in the PR and `known_gaps`. Keep the measured difference without a tolerance or rule edit. Hand the fixture correction to a scenario or fixture author as a separate change; a maintainer decides disputed data authority.
   If the fixture cannot show a fix, keep the PR ready only when a durable test backed by the vmangos source proves the behaviour and the PR names the fixture gap and its author. Otherwise open it as a draft.
   If the item has `reproduce_with = "audit"`, tier 1 cannot show the fix. Commit the fix, run its scenario audit command again and compare its grouped differences with the committed full audit. A maintainer refreshes the full audit separately. Without the prerequisites, open the PR as a draft and hand the audit to a maintainer.
5. Run `./conformance/run <scenario>` once more; it must exit 0 with a matching Tier 1 baseline. Run `cargo fmt --all`. Run no other checks; CI runs them. Open a core PR with [file-pr](../file-pr/SKILL.md).
6. When this PR makes the Behavior done (a scenario, a tier 1 baseline with no rule signatures except accepted Deliberate Deviations, and no open core `known_gaps`), delete the durable tests in `module/tests/` that only repeat what its scenarios check: the same request, with assertions on the same replies or fields. Keep tests that check more than the scenarios do: other cases, rolls, timing, persistence or migration, and LyraCore-only features. List each deleted test in the PR with the scenario step that covers it.

If you change a table schema, read [migration trap §1.2](../../../docs/danger-zones.md#1-do-not-touch-traps) and update every test that inserts into that table.

When setup cannot be repaired or no fix matches the Reference Server, stop and hand the item to a maintainer with the commands you ran and their output. Keep scenario defects with the scenario author. Every review finding must become an automated check that fails on the old code before its fix merges: a scenario variant (for example a second Character or a reconnect), a property check, a strictness mutation or a fixture check. List review findings that CI missed in the PR, each tagged as uncovered situation, loose rule, fixture artefact, broken invariant or client rejection. Keep scenarios, Golden Traces, Equivalence Rules and the harness pin out of an implementation PR. Preserve the tests and required rungs, except durable tests that step 6 retires; add no skips or weaker rules.

## Data importer

1. Run `./conformance/scoreboard --json`. Take the first `kind = "data_import"` item. Read the
   Behavior's importer gaps and `summary.data_coverage.systems` for their source paths and archived
   port census counts. Run its `next_command` to locate Compatibility Manifest findings.
2. Fix World Source translation or imported representation in core. Use the gap's evidence to
   reproduce the finding with a local import plan; follow [data ingestion](../../../docs/data-ingestion.md).
   Keep source rows local. A maintainer handles any apply to a live Realm.
3. Update only gaps the evidence closes. Report the plan counts and remaining findings in a core
   PR with [file-pr](../file-pr/SKILL.md). A scenario author owns missing scenarios; an implementer
   owns Module behavior. Mixed Behaviors can have separate work items for both roles.

## Scenario author

1. Run `./conformance/scoreboard --json`. Take its first open item with `kind = "scenario_author"`. Read its Feature Ledger TOML and vmangos source reference.
2. In the harness repository, write a TOML scenario with Fixture Verbs, steps, checkpoints and Equivalence Rules. Follow [scenario format and verb additions](https://github.com/LyraCoreProject/wire-harness/blob/a4b85e96229435959c39dfdfbd832b612f679e45/docs/scenarios.md). Add a needed Fixture Verb to the scenario model and both adapters, with their tests, before recording.
   Register the scenario and its trace in `src/catalogue.rs` as [adding a scenario](https://github.com/LyraCoreProject/wire-harness/blob/a4b85e96229435959c39dfdfbd832b612f679e45/CONTRIBUTING.md#adding-a-scenario) describes.
3. Prepare the local Reference Server as its [adapter README](https://github.com/LyraCoreProject/wire-harness/blob/a4b85e96229435959c39dfdfbd832b612f679e45/adapters/vmangos/README.md) directs. Build `vanilla-wire`, then run the checked recorder, which needs Docker. It captures and compares two samples:

   ```sh
   cargo build --locked --bin vanilla-wire
   adapters/vmangos/reference.sh record-checked scenarios/<scenario>.toml traces/<scenario>.json
   ```

4. Review the scrubbed Golden Trace and open a PR into the harness repository's `main` branch. After it merges, harness CI tags the tested commit. Do not tag by hand. The [automated pin proposal](../../../conformance/README.md#automated-harness-pin-proposals) then moves the core pin; never change `.wire-harness-rev` by hand. After that proposal merges, make one ledger-only core PR: it adds the Behavior's `scenarios` entry and the `known_gaps` the scenario shows, and changes only Feature Ledger TOMLs, never `.wire-harness-rev`, `Cargo.lock` or the Tier 1 baseline. Add no tier 1 test: the scenario stays [unmeasured](../../../conformance/README.md#scenario-catalogue-and-tier-1) until the implementer wires it, and its Behavior is not done before then.

Keep gameplay code with the implementer. Only the recorder writes Golden Traces. Commit no client files, Reference Server data or unscrubbed packet text.
