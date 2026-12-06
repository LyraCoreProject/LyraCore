---
name: lyracore-operator
description: Operate a LyraCore Realm through targeted updates and read-only diagnosis. Use for Native Host deployment, restart, recovery, listener, Realm-address or capacity work. Not for ordinary source implementation.
---

# LyraCore operator

Treat `docs/danger-zones.md` as authoritative for traps and migrations. Follow
[the native operations guide](../../../docs/native-operations.md); it owns the target, the update
steps and the health proof. Establish the actual service configuration before an operation. Stop
before any mutation if the target is missing or ambiguous, or if the approved configuration, the
running process and the Shard inventory disagree.

## Choose one branch

- **Update:** require an explicit request to change a named host. Follow the guide's update steps.
- **Diagnose:** read [`references/diagnose.md`](references/diagnose.md) completely and keep the run
  read-only.
- **Update failure:** preserve the mutation boundary already authorized, switch to the diagnostic
  evidence sequence, and stop at the failed gate. A failure does not authorize a repair outside the
  update workflow.

Finish with the result contract below. Account for every gate, including skipped checks and
unresolved warnings.

## Result contract

Emit concise Markdown with these headings in this order:

```markdown
## Target
- Host / checkout:
- Approved configuration source:
- SpacetimeDB node:
- Commit: <before> -> <after or unchanged>
- Mode: update | diagnose

## Topology
- Expected:
- Discovered:

## Checks
| Check | Outcome | Evidence |
|---|---|---|
| ... | PASS / WARN / FAIL / SKIPPED | bounded fact or log marker |

## Service state
- SpacetimeDB:
- Listeners:
- Connected databases:

## Warnings
- Impact -> remedy

## Blockers
- Failed gate -> required next decision

## Next actions
1. Smallest safe next step
```

`SKIPPED` is a failed deploy gate in update mode. In diagnose mode it means evidence was unavailable;
state what prevented collection. Keep every heading: write `- None` in empty Warnings and Blockers
sections.
