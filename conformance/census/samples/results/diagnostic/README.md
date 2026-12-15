# Diagnostic replay on bc966a53a

This replay uses commit `bc966a53a535e0057108069ecff39aed8a6cd3d0`, its importer output, the original reference recordings and the [shared cinematic step](../setup-messages.md). It does not change either frozen sample score.

## Spells

The [subsequent input audit](../packs/README.md) qualifies the diagnostic causes on 23, 30, 31, 45, 59 and 99. The [movement audit](../packs/opening.md) qualifies the speed protocol findings. These updates leave the observed comparator totals intact.

**Report 22/98 as comparator clean.** The [audit of the other 35](review-35.md) separates frozen permissions from later judgments. The [packet excerpts](packets/README.md) cover all 41 other draws.

The [98 staged draws](spells.tsv) exclude 14 and 24. Draw 32 remains ineligible for the party action. Counts below overlap.

| Check | Draws |
| --- | ---: |
| No reported differences, including checkpoint opcode order and the selected opening checks | 16 |
| No comparator differences when the independent opcode order check is omitted | 22 |
| Earlier triage count, including 35 manual judgments | 57 |
| Remaining differences confined to the four causes already routed | 7 |

The 16 exact matches are draws 7, 9, 13, 17, 19, 40, 41, 55, 56, 57, 58, 61, 68, 85, 97 and 98. Exact here means agreement under the trace comparator plus the order and selected opening checks. It does not require identical raw GUIDs. The broader 57 also allow consistent GUID remapping, per-object batching, incidental weather, a regeneration phase observed in the repeat, and the independently decoded 588 on draw 43. This is a triage count. No random rate was verified.

[Primary findings by frequency](causes.tsv) assign one group per remaining draw, including the ineligible fixture. A movement discrepancy can be sensitive to timing, initial position or terrain. The table identifies what differs without assuming a distinct defect in every group. The routed-only rows are full-health heal logs (2, 64, 95), item caster after reagent consumption (46), object loot (44) and transient tracking clearing (10, 54).

The first diagnostic for draw 7 inherited the frozen Rogue slot override. The new build puts manual 21302 in the original reference slot 25. Replaying with that slot matched. For draws 22, 43, 44, 77 and 99, a separate transport capture verified 588 directly. The packed caster, spell, single effect, effect kind and one target agree after binding the object or item to the target in 306. The original diagnostic reports retain the pinned decoder errors. Other decoder differences remain visible in the review.

## Creatures

All [16 selected replays](creatures.tsv) agree with the reference on both the 18761 kill log (501) and the stopping attacker, direction, count and dead flag (324). Draw 2 has no stops on either side. Its second flight now begins 1,334 ms after arrival, above the source minimum of 800 ms.

All 16 still show comparator differences. The 15 combat cases other than draw 2 report a decoder gap on 482. Combat rolls, XP, loot and movement can vary. The table retains the two spell sequences and XP amounts alongside the candidate.

### Opening correction

The earlier report incorrectly called two abilities absent. The extractor skipped the opening. **Both creatures cast and swing before the first player request.** The [updated table](creatures.tsv) separates opening, later and complete spell sequences. The [opening audit](../creatures/opening.md) explains the time bounds.

| Draw | Reference first and repeat | Combined build |
| --- | --- | --- |
| 8, entry 3114 | 3248 starts at +176 and +1377 ms, goes at +280 and +1478 ms. First swing at +776 and +775 ms. | 305 and 306 for 3248 at opening indices 29 and 30. Swing at index 32. |
| 28, entry 2025 | 6016 starts during both openings. Go and swing at +730 and +758 ms. | Swing at opening index 29. 305 and 306 for 6016 at indices 33 and 34. |

Both sides already show combat flags in the opening. The diagnostic events were delivered 0–950 ms before the aggro request. The opening decoder omitted their timestamps. Neither case proves a missing ability or a precise difference in the time combat began.
