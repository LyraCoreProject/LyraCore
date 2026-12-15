# Quest mismatches on Core `1263a9aef`

The 26 quests below combine [four follow-ups](results.tsv), [five chest quests](../chests/README.md), [two item starts](seventeen.md) and [15 comparisons on the kills branch](https://github.com/LyraCoreProject/LyraCore/blob/66d61a5c2/conformance/census/quest-kills/results.tsv). Each quest appears once under a difference sufficient to fail it. “Only” counts quests with no other independent failure identified in these reports. It excludes additional independent differences, including the missing kill log. Downstream effects of the same error count once. These counts describe observed failures. They cannot predict passes after a fix.

| Failure sufficient to break the comparison | Quests | Count | Only |
| --- | --- | ---: | ---: |
| Attack stop 324 reports dead 0 instead of 1 after spell 18761, even with 501 excluded | 245, 1126, 2980, 3824, 4642, 5535, 6024, 7731, 7828 | 9 | 0 |
| Reward spell 25716 omits mask 2 and the unit GUID in 306 | 8635, 8679, 8682 | 3 | 3 |
| Spell 22810 rejects type-only lock 43 with reason 23 | 483, 3741, 3761 | 3 | 1 |
| Spell start 305 uses the caster GUID for `cast_item` | 498, 8930 | 2 | 1 |
| Acceptance grants the source item before consuming the starter, reversing 170 and 358 and moving the new item one slot | 123, 637 | 2 | 1 |
| Priest skill grant skips line 78 and rank 50/50 in [fields 748 and 749](5656.tsv) | 5656 | 1 | 1 |
| Drawing Kit spell 12304 accepts a Goober but rejects the rune chests with reason 10 | 3449 | 1 | 1 |
| Lock 259 opens but 305 and 306 omit object mask 2048 and the GUID, and 306 hits the caster | 4681 | 1 | 0 |
| Starter ammunition 2947 splits 100 into 1 and 99, shifting the turn-in slot | 8235 | 1 | 1 |
| Weaker Fortitude replaces stronger after 23948 then 23947, refreshing duration and leaving field 1179 at 43 instead of 54 | 5236 | 1 | 1 |
| Object 16393 gives no objective credit 409, preventing the receipt | 957 | 1 | 1 |
| Mist event credit 408 arrives after 1650 ms against 756 and 768 ms, outside 100 ms tolerance | 938 | 1 | 1 |
| Total | | 26 | 12 |

## Overlap

All nine attack stops also lack 501. The [secondary comparison](https://github.com/LyraCoreProject/LyraCore/blob/66d61a5c2/conformance/census/quest-kills/README.md) removes just 501 and still fails all nine. Quest 498 also lacks the object target in 305, so the object mask difference affects two quests including 4681. Quest 637 sends Sara's GUID instead of the Character in emote 150. Quest 4681 also has an extra field 199 update. The projection checks on 3741, 3761 and 4681 failed too. The counts conservatively withhold sole attribution when independence remains uncertain. For 938 the measured delay establishes the failure but does not isolate a scheduler defect.

## Two later comparisons

[The next kills commit](https://github.com/LyraCoreProject/LyraCore/blob/8db23f04c/conformance/census/quest-kills/results.tsv) raises the total to 28. Both 6085 and 6002 send the caster in `cast_item`, bringing that count to four. Only 6085 adds a case with that difference alone. Quest 6002 also lacks 501 and sends dead 0 in 324, bringing both death counts to ten. Core observations ended before the spirit dialogue.
