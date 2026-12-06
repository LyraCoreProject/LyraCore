---
name: migrate-native-host
description: Move a checkout, branch or Package from the Gateway runtime to the Native Host.
disable-model-invocation: true
---

# Migrate to the Native Host

Read [`docs/migrating-to-native-host.md`](../../../docs/migrating-to-native-host.md) first. It holds
the file map, the patterns and the steps for a local Realm, a branch and Packages. Read `AGENTS.md`
too, and follow it. This skill adds only the rules for an agent.

- Report what needs to move before you change anything: branch Gateway changes, local Realm state,
  Package symbols from the doc's "Package changes" section.
- When the checkout deploys a Realm that has players, stop and do not touch that Realm.
- Before `./lyracore dev down`, tell the user that old local Accounts and Characters do not come
  across, and do not delete old data directories. Ask the user for a password; pass it on stdin
  (`printf '%s\n' "$PASSWORD" | ./lyracore account create TEST --password-stdin`).
- Do not stash or discard the user's work. When the tree is dirty, ask them to commit or stash.
  Record the branch head first with `git branch backup/<branch> HEAD`.
- Save the old Gateway diff outside the repository; it is the specification for the port. Check that
  it is not empty.
- Port each hunk by behaviour, not text, after reading the new code. Tell the user about each hunk
  you skip because the new code has it. Do not delete a test without a replacement; tell the user
  about each test you cannot port.
- Report: sections that applied, each ported and skipped hunk, tests moved or not ported, check
  results and the backup branch name. Complete the
  [comment review](../../../CODING_STANDARDS.md#comment-review) on the ported code and include the
  result. Do not push or open a PR unless the user asks.
