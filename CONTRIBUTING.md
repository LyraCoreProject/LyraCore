# Contributing

LyraCore is a vanilla 1.12.1 server built for developers. A change is accepted when it makes the
server behave more like 1.12.1, fixes a bug, or makes LyraCore easier to build on. It needs evidence
and green checks, and it must be one small piece. Gameplay that 1.12.1 does not have belongs in a
Package, not in core.

## Read first

Three documents are required reading:

1. This file: what gets in and how a pull request is judged.
2. [`CODING_STANDARDS.md`](CODING_STANDARDS.md): how new and changed code is written.
3. [`CORE_TERMS.md`](CORE_TERMS.md): the terms the code, the comments and the reviews use.

Human and agent contributions follow the same
[comment policy](CODING_STANDARDS.md#comments-and-documentation). Code has no explanatory comments by
default; the policy defines which contracts, technical facts, documentation pointers and tool
annotations belong beside it.

Look everything else up when a change needs it. [`docs/README.md`](docs/README.md) lists every
document and who reads it. The ones a first change most often needs:

- [`docs/quickstart-source.md`](docs/quickstart-source.md): from a clone to a connected client.
- [`docs/testing.md`](docs/testing.md): the commands CI runs, tier by tier.
- The recipes for [a new opcode](docs/recipes/add-an-opcode.md) and
  [a new spell effect](docs/recipes/add-a-spell-effect.md): every file and step, in order.
- [`docs/danger-zones.md`](docs/danger-zones.md): schema migrations, publishing, and the traps that
  have broken a Realm.

## Picking a task

A task is one known gap in the [Feature Ledger](conformance/README.md): a `[[known_gaps]]` entry in
a Behavior file under `conformance/features/`. Data Gaps, whose `path` starts with `importer/`, and
gaps marked `needs_real_client = true` are not tasks. Workshop
(`https://workshop.lyracore.example`) lists the open tasks and gives each its gap id, such as
`periodic_leech-3fa2c1d0`.

To claim a task, open an issue whose title is `/claim <gap id>`; the body is ignored. A workflow
answers on the issue. When it accepts the claim, it rewrites the issue into the issue shape, assigns
it to you and labels it `gap` and `in progress`. Keep the rewritten issue's first line: it marks the
gap as held. When it refuses, it says why and closes the issue. Open a draft pull request that says
`Closes #N` within 24 hours, or the claim ends, the issue closes and the gap returns to the pool.
The pull request removes the gap's `[[known_gaps]]` entry from the Behavior file. Comment
`/release` on the issue to give it up.

The maintainers also file issues in one shape (see "The issue shape"). Each says what 1.12.1 does,
what LyraCore does instead and where in the code, and how to fix it.

- `ready-for-agent` means the issue holds everything you need to build it, whether you work alone
  or with an agent.
- An issue with **How to check** in place of **Fix direction** has its code done. It needs a person
  at a real 1.12.1 build 5875 client. If you have one, these are welcome.
- `ready-for-human` needs a maintainer: a decision, a maintainer's Realm, or coordination. Leave
  these to the maintainers.
- `in progress` is taken. Pick another issue.

To start a `ready-for-agent` issue, comment `/claim` as the first line. A workflow assigns the issue
to you and marks it `in progress`. The same 24 hours and `/release` apply. You can hold two claims at
a time, gap claims and issue claims together.

## What gets in

- A bug fix, with how to see the bug before and after.
- A step closer to 1.12.1: a missing opcode, spell effect, mechanic or window, done the way the
  1.12.1 client and server do it.
- A correction where LyraCore and 1.12.1 disagree, with the 1.12.1 fact stated.
- A better developer experience: the CLI, the docs, the tests, and the tools for building on
  LyraCore.
- A Package API addition that a real Package needs.

## What does not

- Gameplay that 1.12.1 does not have, in core. It goes in a Package (see "Building on top").
- Anything from a WoW client or a world database: MPQ or DBC files, models, maps, or a database
  dump. You import your own at run time.
- Code copied from another emulator. Their behaviour is a reference. Their code is not.
- Big or mixed changes. Send one change per pull request, small enough to read in one sitting.

## Building on top

New content and behaviour beyond 1.12.1 live in a Package. `lyracore packages new <name>`
scaffolds one from the Reference Package ladder in the collection. Use `--from` to choose a rung. [`docs/package-api.md`](docs/package-api.md) lists what
a Package may call, and the `package_api_lint` test reports paths outside it. The Official Package Collection,
[LyraCoreProject/packages](https://github.com/LyraCoreProject/packages), takes pull requests under
its own contributing guide.

If your Package needs a core path that the Package API does not list, open an issue. Name the path
and say why you need it. The surface grows by addition. LyraCore has no releases yet, so a Package
targets core `main`.

## How a change is judged

1. The checks pass. CI runs fast checks on every pull request, including forks. A maintainer adds
   the `full-ci` label to run the durable and Native Host checks once on the current head, subject
   to path filters. You need
   not run them first. [`docs/testing.md`](docs/testing.md)
   explains them.
2. The evidence is stated: what 1.12.1 does, and how you know. A packet capture, a DBC field, a
   real client, or the behaviour of an established emulator all count.
3. The code follows [`CODING_STANDARDS.md`](CODING_STANDARDS.md) and uses the glossary terms.
4. A schema change follows [`docs/danger-zones.md`](docs/danger-zones.md): append new columns at
   the end with a default. Native delivery type changes must pass the native protocol check.
5. The title says what changes for a player, a developer or an Operator, for example
   `fix(loot): taking an item from the loot window adds it to the bag`. CI checks its
   conventional-commit form.

## After you open it

Anyone can open a pull request. Only maintainers merge. A maintainer reads it, checks it against
1.12.1 and runs it. The maintainer may finish it on your branch with a rebase, a fix or a test, so
leave "Allow edits by maintainers" ticked. An automated reviewer also comments on each pull request.
Fix what it finds, or reply with the reason you disagree.

When most of what would land is ours, we land our own version with you as a co-author and close
yours with a note. When `main` already has the fix, we close yours and say where. A pull request
that is out of scope is closed with the reason.

## Setting up

You need Linux, macOS or WSL2 on Windows, Rust, and your own 1.12.1 build 5875 client. [`README.md`](README.md) has
the install, and [`docs/quickstart-source.md`](docs/quickstart-source.md) goes from clone to a connected client.
`./lyracore doctor` says what your machine is missing.

The seeded world needs no client data, and most tests run against it. Tests that need your own
client data are ignored by default, so a green run does not cover them.
[`docs/testing.md`](docs/testing.md) names the variables that run them.

## The issue shape

Every issue a maintainer or an agent files uses this shape. A bug report from the template is
welcome as it is, and a maintainer rewrites it into this shape.

- **Title:** one plain sentence that states the defect or the gap, for example "A Warlock cannot
  place a Soulstone on another player".
- **Expected (1.12.1).** What vanilla does, and how that is known. Use **Expected.** for tooling.
- **Actual** (at a commit). What LyraCore does now, with permalinks to the code at that commit.
- **How it shows.** What a player, a developer or an operator sees.
- **Fix direction.** The likely change, in a few sentences.

When the code is done and only a check on a real client remains, **How to check** and **Done
when** replace **Fix direction**.

## Reporting a bug

Open an issue with the bug template: what you did, what you saw, and your Release version, or the
commit and `./lyracore doctor` output of a Source Checkout. If you know what 1.12.1 does instead, say so. Report a security problem in a private
message to a maintainer on the [LyraCore Discord](https://discord.gg/Gakp3XF3D4), never in a public
issue. [`SUPPORT.md`](SUPPORT.md) says what is in scope.

## Working with an AI agent

Working with an AI agent is expected. The agent reads [`AGENTS.md`](AGENTS.md), and the same rules
bind it. Say in the pull request which model and harness made the change.

## Lending your agent

Two steps put your agent to work on a task. You need git and a signed-in
[GitHub CLI](https://cli.github.com/) (`gh auth login`).

1. Run this in a terminal.

   ```sh
   git clone https://github.com/LyraCoreProject/LyraCore && cd LyraCore
   ```

2. Start your agent in that folder and paste this.

   ```text
   Follow .claude/skills/contribute-fix/SKILL.md from start to finish: set up this machine, claim an open task, fix it and open the pull request.
   ```

The agent installs what the machine lacks, claims a task, works from a fork, and puts an evidence
document in the pull request description. Claude Code and Codex also find the file as the
`contribute-fix` skill.

The Contribution check reads that document. When the document is valid, the check names a review
lane:

- **Fast lane.** A test shows the fix and nothing needs a maintainer's judgment. The pull request
  waits for a maintainer's review.
- **Slow lane.** The check lists what a maintainer must judge, such as a changed test, a schema
  change or a fix that no scenario measures. The pull request waits for a maintainer's review of
  those reasons too. [`conformance/README.md`](conformance/README.md#contribution-check) lists them.

Nothing merges automatically, in either lane. Only maintainers merge.
