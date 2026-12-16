# Tied script commands

Freeze this rule with the [movement rule](movement.md) before new hidden replays.
ScriptMgr.cpp:86 orders each table by id, delay and priority. The World rows
for quest starts 4964 and 4975 each contain commands 0, 1 and 7 at delay 8,
priority 0. Their relative order is unspecified.

Read the original table with `script_order.load_rows(db, table, script_id)`.
Bind each command's effects independently on each side using the same row list.
Retain the source and the evidence for each binding. Do not infer attribution
from a permutation that would match.

Pass `scripts=dict(rows=rows, reference=left, candidate=right)` to
`compare_sample.compare`, or supply the same JSON to `--scripts`. Each list
covers the entire ordered packet window, including unrelated traffic.
Each event has a `packet` containing checkpoint, recipient, opcode and all
decoded fields after the existing identity checks. Keep observation times in
the separate timing check. On a proven command reply, include the source
`row` index and a shared `invocation` identifier for that one execution.
Leave unproved packets unbound. They retain their positions.

The comparator checks exact packet multiplicities and content. Only adjacent
replies within one invocation, recipient, checkpoint, table, id, delay and
priority may permute. The action argument must cover every other check,
including timings, properties and effects. An unrelated failure stays a failure.

Publish `script_order.tie_count(reports)` alongside each group's pass count,
using one final report per case. A case counts once only if it passes with
a nonidentical tied order. The original frozen object scores used no such
permutations. Their tie-only pass count remains zero.
