# Quest setup follow-up

**21 of 25 passed.** Four quests showed Core mismatches. All 25 produced comparisons with zero property violations. Argus reused the Wasm from Core `1263a9aefff4a01265a23b80bc06f78b8675cebc`. The [results](results.tsv) match the scenario and Golden Trace hashes in the [first replay](../baseline/solo100/evidence.tsv). That baseline stays frozen.

| Original setup failure | Passed | Core mismatch |
| --- | ---: | ---: |
| Unexpected progress | 19 | 0 |
| Missing seed rows | 2 | 4 |

For each staged collection the test transport checked the exact required count against the items supplied by the fixture and quest. The fixture also needed the original request text for 1465, the Orc Shaman inventory for 1535 and the completion script and broadcast text for 986. The results list granted item stacks. These comparisons test turn-in, leaving acquisition untested.

The other six fixtures needed faction spillover, starting inventory or reward spell data. Quests 7667 and 1394 passed. Two differences remain at turn-in.

* **8635, 8679, 8682** — Spell 25716 (Force Self - Bow) appears in opcode 306. The reference sends target flags 2 and the Character GUID (5, 3 and 11 respectively). Core sends flags 0 and omits the unit.
* **5656** — Spell 19325 teaches Hex of Weakness (9035). The reference adds skill 78 in field 748 and rank 50/50 (3276850) in field 749 of opcode 169. Core omits both fields even with skill ability 10181 present. At this revision, `learned_tabs` admits Warrior and Hunter tabs only.

The two dialogue cases from the first replay fall outside these 25. The [chest follow-up](../chests/README.md) covers five separate quests.
