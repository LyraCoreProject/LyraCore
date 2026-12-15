# First replay of the ordinary solo sample

**18 of 100 quests passed on the first replay** (18.0%, 95% Wilson interval 11.7–26.7%). This rate includes recording and fixture failures. It measures how often the census can demonstrate a match on a remaining quest. Core parity remains unknown for the other 82.

The [draw](README.md) was committed at `3c2ab22af` before recording. All 100 original IDs remain in order. Argus used Core `1263a9aefff4a01265a23b80bc06f78b8675cebc` for every attempt. No quest received a second Core attempt.

| First outcome | Quests |
| --- | ---: |
| Passed | 18 |
| Confirmed Core mismatch | 0 |
| Fixture or setup failure | 27 |
| No verified recording | 55 |

Of 45 verified transactions, 24 produced comparison reports. **18/24 (75.0%, 95% Wilson interval 55.1–88.0%)** passed among those reports. Six reports used incomplete fixtures. The other 21 recordings stopped during setup. This subset favors quests the runner can handle. Neither rate should be extrapolated to all gameplay or combined with the earlier, deliberately selected 209 transactions.

## What the traces cover

* 13 traces start with acceptance and 32 with an active quest. Both paths require a quest log entry, a reward offer, a completion receipt and a cleared log slot. The staged path skips acceptance and prerequisite checks. Eight acceptance traces and 10 staged traces passed.
* The player earned dialogue credit for 3141 and 6566 by selecting the conversation options. Neither received completion credit from a fixture. The kill attempts used a level 60 mage taught Frost Breath (28524). The loot attempts used spawned corpses or chests. None produced a verified turn-in. Quest 957 earned object credit, but the harness required the object GUID on a player update. No failed attempt was replaced with a granted completion.
* Among the 45 verified recordings, fixtures supplied items for 7667, 8876, 592, 2847, 4244, 8865, 1535, 986, 8864, 369, 2541. The [results](results.tsv) give item IDs and quantities for each attempted recipe, including attempts without recordings. Quest 1145 supplied its delivery item on acceptance. The source item column identifies items the quest itself supplies. A staged start can supply that item before login. A granted stack tests payment and reward, leaving acquisition untested.
* Reference checks can repeat after correcting packet expectations or recovering from a memory pause. Only matching reference captures with verified provenance enter replay. [Evidence](evidence.tsv) binds the scenario, trace, seed SQL and first comparison or setup log by SHA-256. [Residuals](residuals.tsv) list differences after the existing census filters for fixture prose, opening data, timing and fractional reputation.

## Why setup failed

The Tier 1 transport expects zero progress on staged collections except quest 1526. It rejected 19 traces that already held the required items. The two dialogue fixtures lacked their event requirements, so Core opened them as complete. The reward fixtures omitted faction spillover rows for 67 and 469, the shaman starting inventory, the Elders' bow spell 25716 or the learn effect from 19325 to 9035. Each affected quest counts once. These inputs need correction before a comparison can establish a Core defect.

The [per-quest results](results.tsv) also retain unusable entries, unsupported scripts, missing turn-in relations, failed reference checks and other recording limits. No result here changes after a later fix.
