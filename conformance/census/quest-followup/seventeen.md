# Seventeen quest replays after fixture repairs

**15 passed, two showed Core mismatches and none had property violations.** All 17 produced comparisons.

Argus used the original Core Wasm from `1263a9aefff4a01265a23b80bc06f78b8675cebc` for all 17 quests. The [frozen first replay](../baseline/solo100/first-replay.md) still counts 15 as unrecorded and two as setup failures. The [follow-up measurements](seventeen.tsv) list granted items and identify each scenario, Golden Trace and Core comparison by SHA-256. Counts use the same filters as the first replay.

## Item starts

The fixture supplied each starter from the patch 10 item template. The Character accepted the quest using the owned item's GUID. The seven traces cover acceptance through reward. **Five passed.** Quests 7738, 8496, 4882, 485 and 5202 keep their starter as a required item. Quest 8496 also received 30 of each required bandage.

**Two mismatched.** Quest 123 exchanges item 1307 for 2223. Quest 637 exchanges 4433 for 4432. In both cases vMaNGOS sends opcode 170 before 358 and reuses backpack slot 25. Core grants the new item in slot 26 before removing the old one. This changes the order of the two packets and which of fields 536–539 change on acceptance and turn-in. The order follows `accept_offered_quest` in `module/src/quest.rs`. Neither case had a property violation.

## Multiple stacks

All four quests passed. The fixture verified the owner and total quantity across distinct backpack stacks before replay. Quests 7798 and 7823 accepted donations of 60 cloth. The latter required the previous donations 7820–7822 to be rewarded. Quests 7626 and 2763 started in the log with their materials supplied. These checks cover consumption and reward. They do not measure how the player acquired the materials.

## Repeat reward offers

All four quests passed. Each uses Method 0, so the server checks eligibility again when the Character chooses a reward. The first fixtures had omitted prerequisite history. The new fixtures staged that history on disposable Characters and kept the actual reward choice in the trace.

| Quest | Prerequisite state |
| --- | --- |
| 5890 | 4102 rewarded and Skinning at 1 |
| 8766 | 8756 rewarded and faction 910 at 42,000 standing |
| 4785 | 4784 active in the first slot. The reward advances that quest and clears 4785 from the second slot. |
| 7941 | 7885 rewarded |

## Dialogue

Both quests passed. The original recordings for 3141 and 6566 already contained the dialogue selections and event credit. Replay now loads the event requirement, menu chain and completion script for each quest. The fixture preserves embedded newlines in option labels. Thrall's opening menu also lists Hidden Enemies (5726).

## Additional difference on quest 637

Sara Balloo's emote at turn-in is opcode 150, kind 13. The first fixture lacked the female display row for model 1670. Adding it produced the correct name and text. The one GUID in the packet still differs. The reference sends the Character (3) and Core sends Sara (`0xf130000a87000001`). The MonsterEmote branch in `crates/lyracore-protocol/src/codec/social.rs` uses the sender. This is a second difference on a quest already counted as a mismatch.
