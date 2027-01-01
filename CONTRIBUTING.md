# Contributing

LyraCore is a World of Warcraft 1.12.1 server built for developers. A change gets in when it makes
the server behave more like 1.12.1, fixes a bug, makes LyraCore faster, or makes it easier to build
on. It must be one small piece, with evidence that it works.

Anyone can open an issue or a pull request. You need a GitHub account and a fork, and no rights in
this repository. Only maintainers add labels and merge.

## Read first

Read three documents before you change code:

1. This file: what gets in, and how a pull request is judged.
2. [`CODING_STANDARDS.md`](CODING_STANDARDS.md): how code is written here, and when it may have a
   comment.
3. [`CORE_TERMS.md`](CORE_TERMS.md): the terms that code, tests and pull requests use.

Look up the rest when you need it. [`docs/README.md`](docs/README.md) lists every document. A first
change most often needs:

- [`docs/testing.md`](docs/testing.md): how to run one test, and what each check does.
- [`docs/architecture.md`](docs/architecture.md): which part of the server owns what.
- The recipes for [a new opcode](docs/recipes/add-an-opcode.md) and
  [a new spell effect](docs/recipes/add-a-spell-effect.md).
- [`docs/danger-zones.md`](docs/danger-zones.md): what to know before you change a table or publish.

## Choose what to do

| You want to | Do this |
| --- | --- |
| Report a bug | [Open an issue](#reporting-a-bug). |
| Fix a bug | Search the [issues](https://github.com/LyraCoreProject/LyraCore/issues) and pull requests for it. If an issue is labelled `ready-for-agent`, [claim it](#picking-a-task). If an open issue has no such label and nobody works on it, comment that you are taking it, then [make the change](#making-a-change). If someone already works on it, comment there instead of starting a second fix. A small bug needs no issue: [make the change](#making-a-change) and describe the bug in the pull request. |
| Close a known gap between LyraCore and 1.12.1 | [Pick a gap and claim it](#picking-a-task). |
| Write a Package | [Build on top](#building-on-top). A Package needs no change here. |
| Correct a document | [Make the change](#making-a-change). It needs no issue and no evidence. |
| Propose something larger | Open a feature request before you write code. |

### Which repository

| Part | Repository | Branch for pull requests |
| --- | --- | --- |
| Server, importer, documents, Feature Ledger | this one | `main` |
| The `lyracore` command | [`lyracore-cli`](https://github.com/LyraCoreProject/lyracore-cli); see [the steps](docs/agents/cross-repo-cli.md) | `main` |
| Official Packages | [`packages`](https://github.com/LyraCoreProject/packages) | `main` |
| World Editor | [`Meld`](https://github.com/LyraCoreProject/Meld), which has no issue tracker: open issues here | `lyracore` |
| Recorded conformance scenarios | [`wire-harness`](https://github.com/LyraCoreProject/wire-harness) | `main` |
| The website, except its documentation pages, which come from `docs/` and `packages/README.md` here | [`LyraCoreProject.github.io`](https://github.com/LyraCoreProject/LyraCoreProject.github.io) | `main` |

If a maintainer or an issue names another branch, use that one.

## What gets in

- A bug fix, with how to see the bug before and after.
- A step closer to 1.12.1: a missing opcode, spell effect, mechanic or window, done the way the 1.12.1
  client and server do it.
- A correction where LyraCore and 1.12.1 disagree, with the 1.12.1 fact stated.
- A better developer experience: the CLI, the documents, the tests and the tools for building on
  LyraCore.
- A Package API addition that a real Package needs.

## What does not

- **New Core code that names a specific 1.12 creature, place or quest,** such as a boss fight. It
  belongs in a Package. A fix to such code that is already in Core is welcome. See
  [where the project is going](#where-the-project-is-going).
- **Gameplay that 1.12.1 does not have.** It belongs in a Package too.
- **Anything from a WoW client or a world database:** MPQ or DBC files, models, maps or a database
  dump. Everyone imports their own.
- **Code from another emulator, copied or translated.** Use their behaviour as a reference. vMaNGOS is
  GPL, and LyraCore is licensed under MIT or Apache 2.0.
- **Big or mixed changes.** Send one change per pull request, small enough to read in one sitting.

Unless you say otherwise, any contribution you submit is licensed under MIT OR Apache-2.0, without
additional terms.

### Where the project is going

Core is the engine: the rules that hold for every creature, place and quest. The content of 1.12
belongs in Packages. Core still holds a lot of code for single bosses, dungeons and quests, and 0.3
starts to move it out, dungeons and raids first. Please add no more of it.

0.2 comes first and makes the server faster. A 0.1 Realm will keep its database when it moves to 0.2.
0.3 also changes how a Package is written. We plan for a Package to describe a boss in TypeScript, and
later to add and change quests, items and creatures. Open an issue before you start on one of these, so
that you do not build it twice.

**LyraCore should run faster than any other 1.12.1 server.** With the same players in the same places,
it should use less CPU and answer sooner. We are not there yet: vMaNGOS, which we measure against, still
uses less CPU. [#2247](https://github.com/LyraCoreProject/LyraCore/issues/2247) has the numbers and the
next steps, and [#2257](https://github.com/LyraCoreProject/LyraCore/issues/2257) the larger change that
could pass it. Speed must not cost correct 1.12.1 behaviour, saved progress or live reload.

## Making a change

You need Linux, macOS or [WSL2 on Windows](docs/windows.md). To correct a document you need only git.
To change code, install what [`docs/requirements.md`](docs/requirements.md) lists; `./lyracore doctor`
says what is missing. Most tests need no game client and no world import.

The commands below use the [GitHub CLI](https://cli.github.com/), signed in with `gh auth login`. You
can fork and open the pull request on the website instead. Then run
`git remote add upstream https://github.com/LyraCoreProject/LyraCore.git` in your clone, run
`./conformance/evidence` without `--pr`, and paste what it prints at the end of the description.

1. **Fork and clone.** The clone has your fork as `origin` and this repository as `upstream`.

   ```bash
   gh repo fork LyraCoreProject/LyraCore --clone
   cd LyraCore
   ```

   If you already have a clone of this repository, run `gh repo fork --remote` in it. That gives the
   same two remotes. A checkout from `install.sh --source` is at a Release tag, so step 2 matters.

2. **Branch from the newest `main`.**

   ```bash
   git fetch upstream
   git switch -c fix/loot-window upstream/main
   ```

3. **Write a test that fails, then fix the bug.** [Run one test](docs/testing.md#run-one-test) gives
   the commands. Put the test in a new file under the crate's `tests/` folder where you can:
   [the evidence](#the-evidence-document) can then show that it fails without your fix. A unit test
   beside the source is fine when only that reaches the code. The evidence cannot show it failing, so
   the pull request goes to the slow lane.

4. **Check the format, commit and push.** `scripts/check fmt scans` also checks the links in the
   documents and the structural rules of the source. It does not build the server, and needs Python
   3.11 or newer.

   ```bash
   cargo fmt --all
   scripts/check fmt scans
   git commit -a -m "fix(loot): taking an item from the loot window adds it to the bag"
   git push -u origin fix/loot-window
   ```

   `git commit -a` leaves out new files. Add those with `git add` first. For a change to documents
   only, skip the first two commands. CI runs them.

5. **Open a draft pull request** and fill in the template.

   ```bash
   gh pr create --draft --repo LyraCoreProject/LyraCore --base main
   ```

   The title says what changes for a player, a developer or an Operator, as in the commit above. CI
   checks its form: `type(scope): summary`, where the type is `feat`, `fix`, `perf`, `refactor`, `test`,
   `docs`, `build`, `ci`, `chore` or `revert`. The scope is optional: any lower-case word for the part
   you changed. Leave "Allow edits by maintainers" ticked. Say which AI model and tool made the change, if
   one did.

6. **Add the evidence document**, as the next section says. A change that touches no Rust file outside
   `native-host/` needs none.

7. **Wait for the checks and fix what fails.** On your first pull request GitHub holds most checks
   until a maintainer approves the run. The fast checks then take about a quarter of an hour. You need
   not run them all yourself. [`docs/testing.md`](docs/testing.md#what-runs-on-a-pull-request) lists
   them, and says which ones wait for a maintainer.

8. **Mark it ready** with `gh pr ready`, or on the website, when those checks pass. That asks for the
   review and starts one more check. After the review a maintainer starts the long checks. Fix what they
   report as well.

### The evidence document

A pull request from outside the project that changes a Rust file outside `native-host/` carries an
evidence document at the end of its description. It shows that your test fails without your change and passes with it.
Commit and push first, then run this with your own test and pull request number:

```bash
./conformance/evidence --base upstream/main \
  --test lyracore-module weather forced_weather_is_per_zone_and_a_refusal_leaves_every_row_unchanged \
  --pr 1400
```

Keep `--base upstream/main`: without it the command compares with `main` of your fork, which may be old.
`--test` takes three values: the crate, the test file without `.rs`, and the test's name. For a unit
test, use `lib` as the second value and the test's full path as the third. A unit test of the Module also
needs `--features debug_reducers`. `--pr` writes the document into the description with the GitHub CLI. Run the
command again after every push, because the document names your commit.
[Pull request evidence](conformance/README.md#pull-request-evidence) has the rest.

The Contribution check reads the document and names a review lane:

- **Fast lane:** the test shows the fix, and nothing needs a maintainer's judgment.
- **Slow lane:** the evidence is valid, and the check lists what a maintainer must judge, such as a
  changed test, a schema change or a fix that no scenario measures. This is a normal result.
- **Failed:** each item says what to run.

A change that touches no Rust file outside `native-host/`, such as one to a workflow, a Python script or
the Native Host, needs no evidence document. The check passes and names the slow lane. Say in the
description how you tested the change.

## Picking a task

A task is one known gap in the [Feature Ledger](conformance/README.md): a `[[known_gaps]]` entry in a
file under `conformance/features/`. Each says what 1.12.1 does and where LyraCore differs. Run this from
the root of an up-to-date checkout to list the open tasks with their gap ids:

```bash
python3 -B - <<'PY'
import sys
from pathlib import Path

sys.path.insert(0, "scripts")
from issue_claims import load_ledger

for gap in load_ledger(Path(".")).values():
    if gap.is_task:
        print(f"{gap.gap_id}  {gap.path}\n    {' '.join(gap.description.split())}")
PY
```

It leaves out two kinds of gap that you cannot claim: Data Gaps, whose `path` starts with `importer/`,
and gaps marked `needs_real_client = true`.
[These issues](https://github.com/LyraCoreProject/LyraCore/issues?q=is%3Aopen+label%3Agap) show which gaps
other people hold.

**To claim a gap**, open a blank issue whose title is `/claim <gap id>`, such as
`/claim periodic_leech-3fa2c1d0`. The body is ignored. Add any comment to the issue straight away:
GitHub can assign it to you only after you comment. If nothing answers within fifteen minutes, the gap
is not claimed yet; the workflow tries again once a day. A workflow answers on the issue:

- It accepts: it rewrites the issue to describe the gap, assigns it to you and labels it. Keep the
  first line that it wrote, which marks the gap as held.
- It refuses: it says why and closes the issue.

**To claim an issue**, comment `/claim` as the first line on an open issue labelled `ready-for-agent`.
Such an issue holds everything you need to build it. There may be none.

The same rules hold for both:

- Open a draft pull request that says `Closes #N` within 24 hours, or the claim ends.
- You can hold five unfinished claims at a time. A claim stops counting when your pull request that says
  `Closes #N` is marked ready for review. It counts again if the pull request returns to draft.
- Comment `/release` on the issue to give it up.

A pull request that closes a gap also removes the gap's `[[known_gaps]]` entry.

Other labels: `in progress` is taken. `ready-for-human` needs a maintainer. An issue with **How to
check** in its text has its code done and needs a person with a real 1.12.1 client. If you have one,
these are welcome.

## How a change is judged

1. The checks pass. After review, a maintainer adds the `full-ci` label, which starts the long checks.
2. The evidence is stated: what 1.12.1 does, and how you know. A packet capture, a DBC field, a real
   client, or the behaviour of an established emulator all count.
3. The code follows [`CODING_STANDARDS.md`](CODING_STANDARDS.md) and uses the glossary terms.
4. A schema change follows [`docs/danger-zones.md`](docs/danger-zones.md).

A maintainer reads the change, checks it against 1.12.1 and may run it. They may finish it on your branch
with a rebase, a fix or a test. Fix what a review finds, or reply with the reason you disagree. LyraCore
is maintained by a few people in their spare time, so an answer can take a while.

When most of what would land is ours, we land our own version with you as a co-author and close yours
with a note. When `main` already has the fix, we close yours and say where. A pull request that is out
of scope is closed with the reason.

## Building on top

New content, and behaviour beyond 1.12.1, live in a Package: scripts in TypeScript, spell changes,
client addons, Rust code, or any mix of these. In a [Source Checkout](docs/quickstart-source.md) with a
running Realm:

```bash
./lyracore packages new my-package    # copies a small example into packages/my-package
./lyracore packages apply             # builds it and applies it to the Realm
```

[`packages/README.md`](packages/README.md) explains the parts of a Package and what 0.1 can apply.
[`docs/package-api.md`](docs/package-api.md) lists what its Rust code may call, and names the version of
that API. Keep the Package in its own Git repository: `lyracore packages add` accepts a Git URL.

The [Official Package Collection](https://github.com/LyraCoreProject/packages) takes pull requests under
its own contributing guide.

If your Package needs a Core path that the Package API does not list, open an issue here. Name the path
and say why you need it.

## Reporting a bug

Open an issue with the bug template: what you did, what you saw, and your Release version, or the commit
and `./lyracore doctor` output of a Source Checkout. If you know what 1.12.1 does instead, say so.
[`SUPPORT.md`](SUPPORT.md) says what is in scope. A coding agent can
[find the cause and draft the report](SUPPORT.md#let-your-coding-agent-look-into-it), for a Release or a
Source Checkout.

Never report a security problem in a public issue. [`SECURITY.md`](SECURITY.md) says how to report one.

### The issue shape

A bug report from the template is welcome as it is. Issues that maintainers and agents write use this
shape:

- **Title:** one plain sentence that states the defect or the gap, for example "A Warlock cannot place a
  Soulstone on another player".
- **Expected (1.12.1).** What vanilla does, and how that is known. Use **Expected.** for tooling.
- **Actual** (at a commit). What LyraCore does now, with permalinks to the code at that commit.
- **How it shows.** What a player, a developer or an Operator sees.
- **Fix direction.** The likely change, in a few sentences.

When the code is done and only a check on a real client remains, **How to check** and **Done when**
replace **Fix direction**.

## Working with an AI agent

Working with an AI agent is expected, and the same rules bind it. Most agents read
[`AGENTS.md`](AGENTS.md) by themselves.

### Lending your agent

Two steps put your agent to work on a known gap. You need git and a signed-in GitHub CLI.

1. Run this in a terminal.

   ```sh
   git clone https://github.com/LyraCoreProject/LyraCore && cd LyraCore
   ```

2. Start your agent in that folder and paste this.

   ```text
   Follow .claude/skills/contribute-fix/SKILL.md from start to finish: set up this machine, claim an open task, fix it and open the pull request.
   ```

The agent asks you before it installs software or needs your password. It works from your fork and opens
the claim and the pull request with your GitHub account, so read what it wrote. Claude Code and Codex also
find the file as the `contribute-fix` skill.
