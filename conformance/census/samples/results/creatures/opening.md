# Opening event audit

The [event inventory](opening-events.tsv) covers 200 references, 100 valid frozen candidates, 16 diagnostic candidates and 21 previously withdrawn candidates. It lists zero-based packet indices, phase, opcode, participant and spell where decoded. The last column counts every opening opcode, including unrelated login traffic. Creature cast counts exclude player login spells.

| Side | Draws | Combat flag in opening | Cast start or go | Swing | AI reaction or attack start |
| --- | ---: | ---: | ---: | ---: | ---: |
| First reference | 100 | 79 | 27 | 3 | 1 |
| Repeat reference | 100 | 79 | 29 | 3 | 1 |
| Frozen Core | 100 | 80 | 29 | 62 | 0 |
| Diagnostic Core | 16 | 15 | 5 | 13 | 0 |
| Withdrawn Core | 21 | 18 | 0 | 18 | 0 |

The [frozen protocol](../../RULES.md#first-replay-protocol) requires the creature's behavior, actual retaliation and causal order. The recipe specifies an opening interval. Opening events therefore count when deciding whether a creature attacked, cast or otherwise acted. They do not count as replies to later requests. The pinned comparator treats opening packets separately. The previous summary filtered them out, causing false claims about absent abilities. No scored failure depended solely on that filter. The 86 death-stop findings, 12 refused attacks, flight interval and fear refusal all have separate evidence in their action windows. No replay was needed.

## What the clock establishes

The runner drains login packets before it waits for the opening window. Each saved pre-window snapshot was checked as a prefix of its candidate trace. The column marked login records a packet already present before the wait. This puts that observation at least 1000 ms before the request, or 6000 ms on draw 67. The connection may have entered combat earlier still.

Opening observations store a null receive time. For packets added during the wait, Core advances in [steps of at most 50 ms](https://github.com/LyraCoreProject/LyraCore/blob/1263a9aefff4a01265a23b80bc06f78b8675cebc/module/tests/conformance/transport.rs#L1038-L1067). Thus each listed Core action in the window is bounded to 0–950 ms before the request, or 0–5950 ms on draw 67. Exact times cannot be recovered from these captures. Unknown timestamps on the reference or superseded captures remain unknown. The first post-opening events column uses recorded milliseconds relative to the named checkpoint.

Draw 6 (Young Threshadon) alone changes from no opening combat bit in either reference to a set bit in both valid Core builds at login. The reference sends 316 and 323 at +74 and +72 ms. Core is already in combat at least 1074 and 1072 ms before those signals. This is additional early engagement evidence. A swing crossing the checkpoint on its own does not prove earlier aggro.

The diagnostic [correction for 8 and 28](../diagnostic/README.md#opening-correction) restores both spells. On frozen draw 28, 6016 also starts and goes during the opening. On frozen draw 8, 3248 starts and goes at aggro +200 ms. The diagnostic table reports opening and post-opening 306 separately.
