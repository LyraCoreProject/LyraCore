# AGENTS.md

We build complex things as simply as possible, and we look for ways to remove complexity.

## Code

- Boy scout rule: fix defects in code you already change. Exceptions: a fix that spreads to other
  files, or that changes behaviour the user must weigh. Name those in one line and carry on. Fix
  everything else, even when it feels too big. That feeling reads high.
- CI runs formatting checks, clippy and fast tests on every PR push. Durable and Native Host checks
  run once when a PR gets the `full-ci` label, subject to path filters, and later pushes skip them.
  Each run takes about half an hour: add the label once, after review and the last push. To rerun
  them after a fix, remove the label and add it again. Do not run them before you open or update a
  PR; push, then fix what CI reports. Run one test locally only to reproduce a CI failure, or to see
  a new test fail before your fix.
- Keep cargo target dirs, worktrees, clones and other large scratch output out of `/tmp` and
  `/dev/shm`, which are often RAM-backed. A throwaway, baseline or review build uses
  `CARGO_TARGET_DIR="$HOME/.cache/lyracore-scratch/<task>/target"` and puts its checkout under
  `$HOME/.cache/lyracore-scratch/<task>/`. Delete that directory when the task is done. Builds in
  the main checkout or a normal worktree keep the default `./target`.

## Working with the user

- A question is a request for an answer. When a message asks rather than instructs ("how hard would
  it be", "what are your thoughts", "why does", "should we", "is it possible", "can X do Y"), answer
  it and edit nothing. When the change is obvious and trivial, answer first, offer the change, and
  ask before you make it.
- Spawn subagents only for breadth or adversarial review. When agents work in parallel, state file
  ownership up front. Choose each subagent's model and effort for its subtask: a cheaper model for
  scoped work, the top tier for hard design, concurrency or adversarial review. The spawning agent
  owns that choice.
- Require implementation and review subagents to read `AGENTS.md` in their checkout. Review the
  combined diff after integrating parallel work.
- Touch production or a live database only when the user tells you to or confirms it. Before you
  touch anything adjacent to one, name it.

## Issues and pull requests

- Check every claim in an issue against the code at the commit you name.
- Open PRs as drafts while iterating; mark them ready when done.
