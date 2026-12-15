# Chest quests after the first replay

The [frozen sample](../baseline/solo100/first-replay.md) counted these five quests as unrecorded. The follow-up keeps Core at `1263a9aefff4a01265a23b80bc06f78b8675cebc`. Argus reused the original Wasm. Only the test transport, reference harness and fixtures changed. No fixes from the object branch entered this run.

The local wire patch on `dc846e1489e94487084000d8e893c35abc3118c4` sends object target mask `0x0800` with a packed GUID for spell casts and item use. It reads the full target GUID in execute logs for effects 33 and 59. All 20 spell codec tests passed. The retained Argus recorder build is `beb83d84058b0904`. The [measurements](results.tsv) identify the exact scenario, Golden Trace and Core report by SHA-256.

On vMaNGOS `d9173eca`, opening with spell 22810 or using the Drawing Kit yielded loot type 2. The player took the requested item from slot zero. Each successful transaction includes a reward offer, opcode 401 and a cleared quest log slot. The first check was Glinting Mud for quest 3741. Its lock 43 has opening type 13 and needs no key.

| Quest | Evidence on the original Core |
| --- | --- |
| 3741 and 483 | Core refused all five casts on lock 43 with opcode 304 result 2, reason 23. The reference returned result 0 and opened each chest. Core skips lock rows that specify only a lock type. |
| 3449 | The Drawing Kit (10445, spell 12304) opened all four rune chests on the reference. Core returned reason 10 (bad targets) four times. Its key check admits only a Goober, so it never reached the loot window. |
| 4681 | Lock 259 also has a skill row. Core opened the chest and completed the quest. Opcodes 305 and 306 lacked the object mask and GUID, and 306 named the caster as the hit. The turn-in had an extra field 199 update. |
| 3761 | The fixture supplied 19 soil samples. The player looted three more from the dirt pile. Core rejected lock 43 with reason 23. The reference rolls one to four samples, and its pickup receipt must equal the loot window count. |

All five quests produced verified reference transactions and Core mismatches. The three lock 43 quests failed before the loot response. The Drawing Kit failed before the cast began. Only 4681 reached a matching completion receipt. Quests 3741, 3761 and 4681 also reported client projection differences. The table counts one outcome per quest, regardless of downstream packet differences.

These observations supersede the direct-use recipes for future measurements. They leave every first-replay outcome unchanged.
