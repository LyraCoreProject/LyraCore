# Why the diagnostic review counted 35 additional draws

**Use 22/98 for the comparator-clean count.** Sixteen also passed the extra order and opening checks. The earlier 57/98 figure was a manual triage count. It included the following 35 draws after review. It cannot be defended as 57 frozen-rule passes. No rule or frozen score changed.

[Per-draw checks](review-35.tsv) list every reported opcode, object field, packet-count difference, change of order relative to other opcodes and the observed identity mapping. The frozen source is [RULES.md at the sample revision, line 7](https://github.com/LyraCoreProject/LyraCore/blob/234716fdd/conformance/census/samples/RULES.md#L7), first committed in 950997cf8 before the draw. It allows consistent GUID renaming and per-object field batching while requiring causal order, multiplicity and timing. It does not waive other differences merely because fields eventually agree.

## Nonoverlapping breakdown by comparator finding

| Draws | Count | What was set aside | Authority and timing |
| --- | ---: | --- | --- |
| 11, 16, 21, 28, 37, 47, 52, 67, 73, 76, 84 | 11 | Different item, owner, container and inventory-pointer GUIDs | Consistent renaming was frozen before scoring. See the separate order caveat below. |
| 18, 20, 26, 27, 33, 34, 36, 39, 42, 50, 53, 60, 65, 69, 74, 88, 89, 90, 91, 92 | 20 | The same GUID differences plus creator fields 10 and 11 in CREATE instead of a later item update | Renaming and batching were frozen before scoring. Creator identity matches on both sides. The two references report it 1–7 ms after creation, Core at creation. Treating the move across other messages as harmless was a later judgment. |
| 38, 71 | 2 | Weather 756 during expiry | Incidental-weather exclusion was a later judgment. The frozen alternatives do not list weather. |
| 78 | 1 | Weather and one regeneration tick of phase difference in fields 22 and 28 | Later judgment. First starts at 1738/1797, repeat and Core at 1717/1797. Matching the repeat does not authorize a timing waiver. The last health update also differs by more than the 500 ms cap. Leave unresolved. |
| 43 | 1 | Pinned decoder could not parse 588 | Later evidence. A supplemental capture decodes one effect 59 bound to the same object as 306. GUID renaming was frozen, but substituting a later capture for missing primary bytes was not. |

## Counts by rule and overlap

* **31** used the frozen GUID rule. Each item's low identifier matches field 0 and the equipped or backpack pointer, with owner and container equal to the player. The table gives both reference pairs and the diagnostic pair.
* **20** of those 31 used the frozen per-object batching rule for the creator pair. **29** of all 35 also differ in the number of 169 packets in at least one checkpoint. A changed packet count does not establish a lost field.
* **32** of the 35 have a 169 packet at a different point relative to other opcodes. This includes 29 inventory cases and the three weather cases. For each checkpoint the audit counts how many non-169, non-weather packets precede each update, then compares the sets of counts. Only 11, 43 and 47 retain the same set. Even on 11 and 47 the inventory pointer is split from the consumed-slot clear. The non-169 sequence after removing weather agrees for every draw. Treating all such interleaving as harmless was a **later judgment**, beyond the frozen permission to batch fields on one object. The audit cannot certify the full causal sequence from those counts.
* **3** used later weather exclusions, **1** of those also used a later regeneration-phase judgment, and **1** used supplemental decoder evidence.

The figures in this section overlap. The first table partitions all 35. Keep them separate from the comparator-clean set.
