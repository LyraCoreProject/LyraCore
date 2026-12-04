# AGENTS.md

We build complex things as simply as possible, and we look for ways to remove complexity.

## Code

- Boy scout rule: fix defects in code you already change. Exceptions: a fix that spreads to other
  files, or that changes behaviour the user must weigh. Name those in one line and carry on. Fix
  everything else, even when it feels too big. That feeling reads high.
- CI runs every check. Run one test locally only to reproduce a CI failure or to see a new test
  fail before your fix. Durable and Native Host checks run when a PR gets the `full-ci` label and
  cost scarce runner starts: add it once, after review and the last push. To rerun them, remove the
  label and add it again.
- Keep cargo target dirs, worktrees and clones out of `/tmp` and `/dev/shm` (often RAM-backed). A
  throwaway build uses `CARGO_TARGET_DIR="$HOME/.cache/lyracore-scratch/<task>/target"`; delete it
  when done.

## Working with the user

- A question is a request for an answer. When a message asks rather than instructs, answer it and
  edit nothing. When the change is obvious and trivial, answer, offer the change and ask first.
- Spawn subagents only for breadth or adversarial review. State file ownership up front, choose
  each subagent's model for its subtask, require it to read this file, and review the combined
  diff.
- Touch production or a live database only when the user tells you to or confirms it. Name
  anything adjacent to one before you touch it.
