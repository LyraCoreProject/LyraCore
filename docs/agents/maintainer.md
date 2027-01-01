# Maintainer runbook for agents

These rules bind an agent that works for a maintainer: someone who can push to
`LyraCoreProject/LyraCore`. [`AGENTS.md`](../../AGENTS.md) still applies in full.

## Carry the work through

- A request to fix or build something includes the branch, the commits and the pull request. Open it, then
  report. Merge when the user has said so for this pull request or for the job that it belongs to.
- Only the work that needs a playtest or a decision waits for the user. When you reach such a wait, do the next
  open item of the job in the same turn. A text or a fix that the answer may still change is worth a draft pull
  request now: add to it later. End the turn when each open item is done, running, or blocked by something that
  you name.
- Put the small fixes of one batch in one pull request, with one commit for each fix. A change that needs its
  own review gets its own pull request.
- When one pull request replaces others, close those after the replacement is merged.
- A model, an agent or a priority that the user picks applies to the job at hand. Save it to memory only when
  the user says that it is a standing rule.
- The [Feature Ledger](../../conformance/README.md) is the one list of differences from vMaNGOS. Record each
  confirmed difference there as a known gap, in the same turn that you find it, and summarize them in chat.

## Checks

- [`docs/testing.md`](../testing.md#what-runs-on-a-pull-request) lists what runs and when. The long checks
  run once when a pull request gets the `full-ci` label, and later pushes skip them. Add the label once, when
  the review is done, the pull request is marked ready and each ordinary check has passed on its last commit.
  A draft skips `host-tests`, so mark it ready and wait for that check first. To rerun the long checks after a
  fix, remove the label and add it again.
- All agents share one GitHub limit of 5,000 requests an hour. Wait for checks with the pull request watch of
  your app, or with one background loop that sleeps two minutes or more between reads.
- On a machine that you share with other agents or with the user, run one build, test or test loop at a time,
  each of them under the build lock: `flock -o ~/.cache/lyracore-build.lock ./lyracore dev up`.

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
