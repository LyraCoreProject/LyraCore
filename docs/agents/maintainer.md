# Maintainer runbook for agents

These rules bind an agent that works for a maintainer: someone who can push to
`LyraCoreProject/LyraCore`. [`AGENTS.md`](../../AGENTS.md) still applies in full.

## Checks

- [`docs/testing.md`](../testing.md#what-runs-on-a-pull-request) lists what runs and when. The long checks
  run once when a pull request gets the `full-ci` label, and later pushes skip them. Add the label once,
  after review and the last push. To rerun them after a fix, remove the label and add it again.
- On a machine that you share with other agents, hold the build lock while you build:
  `flock -o ~/.cache/lyracore-build.lock ./lyracore dev up`.

## Subagents

- Spawn subagents only for breadth or adversarial review. When agents work in parallel, state file
  ownership up front. Choose each subagent's model and effort for its subtask: a cheaper model for scoped
  work, the top tier for hard design, concurrency or adversarial review. The spawning agent owns that
  choice.
- Require implementation and review subagents to read `AGENTS.md` and this page in their checkout. Review
  the combined diff after integrating parallel work.

## Pull requests from outside

- Use the [`pr-review`](../../.claude/skills/pr-review/SKILL.md) skill to take one to completion.
- GitHub holds the workflows of a first-time contributor until a maintainer approves the run. Read the
  diff first, including workflows, build scripts and dependencies.
- The [Contribution check](../../conformance/README.md#contribution-check) needs `pull_request_target`,
  which GitHub blocks in a public repository unless an Actions policy allows it. While it is blocked, the
  check and the signature ratchet end in `Startup failure`. Run the check by hand:
  `gh workflow run contribution-check.yml -f pr=<number>`. That run writes only a job summary, so the
  contributor sees no comment. The `ratchet` check has no manual run and `main` requires it. Until the
  policy allows it, run
  `python3 conformance/check_ratchet.py --base <merge-base baseline> --current <head baseline> --labels <labels JSON>`
  as `conformance-ratchet.yml` does. An organization admin then merges with the ruleset bypass.
- The `conformance-accept-signature` label accepts an added rule signature. Apply it only when every
  flagged signature is explained in the pull request.
- A contributor cannot push the paired branch that a
  [breaking Core change](../testing.md#the-packages-stage) needs in the Official Package Collection. Push
  it for them.

## Realm operations

- For an update of a deployed Realm or a read-only diagnosis of one, use the `lyracore-operator` skill.
  [`docs/danger-zones.md`](../danger-zones.md) is the authority on what is safe. Require a named host
  before any mutation.

## The `./lyracore` CLI

- Before you change `./lyracore` behaviour or its pin, read [`cross-repo-cli.md`](./cross-repo-cli.md).
  The CLI source is the `lyracore-cli` repository, not the installed cache in `.lyracore/cli/`.

## Visual and design work

- For any non-trivial UI, layout or copy change, build several distinct static mocks first, publish them
  as an HTML page, report the URL, and stop. Edit real components only after the user picks one.
- Standing constraints: information-dense, no decorative card or pill chrome, no light-gray subtitle lines
  above sections, minimal copy, no em dashes.
