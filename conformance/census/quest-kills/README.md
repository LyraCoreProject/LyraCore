# Solo quest follow-up by recipe

These are 27 fixed draws from [solo100](../baseline/solo100/README.md). The [results](results.tsv) keep the original rank and report only this assignment. Seven pass, 17 show Core mismatches and three remain blocked. Blocked rows remain in the sample. No replacement draws or gameplay changes were made.

| Shared recipe | Quest IDs |
| --- | --- |
| Reward packets | 8275, 5925, 8235, 892, 5236, 286, 8822 |
| Corpse loot | 1126, 3824, 4642, 7731, 6024, 8333 |
| Kill credit | 245, 7828, 5535, 2980 |
| Object interaction | 498, 4288, 957 |
| Turn-in target | 8930, 95 |
| Escort | 4770, 938 |
| Scripted encounter | 6002, 6085, 1324 |

No quest in this set has an area trigger relation. Targeted item use occurs in the object, turn-in and encounter recipes.

Argus recorded [vMaNGOS d9173eca](https://github.com/vmangos/core/tree/d9173eca3ea08dd985c52dabbcc826898d1d0b77) with world revision `464179081673cfd240f7ffe7f0daf96bca0b5a70` and binary SHA-256 `6fadf9dd692fdffccec1ad75aea15ff3e8d75b92a162f750f6affc9da6fd7d88`. Tier 1 replayed Core `1263a9aefff4a01265a23b80bc06f78b8675cebc`. Both captures must show the quest log entry, intended action, offer, receipt and cleared slot. The first valid Core comparison is final. A deterministic difference present against both captures can settle a failure before a later random outcome.

The [evidence](evidence.tsv) binds the original and revised TOML, first and repeat recordings, disposable world seed, Tier 1 report and Core observations by SHA-256. A dash means no artifact. The [attempts](attempts.tsv) start at the [original outcome](../baseline/solo100/results.tsv) and preserve subsequent recipes and recording batch logs. A pair can need manual adjudication even when both recordings completed. Raw captures stay private.

## Reward packets

The adapter decodes faction visibility (291) and records standings (292) separately from the required receipt (401). We check their actual indices, values and order. The solo transaction comparison allows fixture prose, GUID mapping and per-object update batching. Network arrival times include reference transport latency. Script durations and effect ordering are checked separately. Quests 8275 and 5925 both start at acceptance and include the follow-up offer.

## Corpse loot and death packets

The revised recipe kills the source creature with 18761, opens the corpse and uses the slot of the required entry in opcode 352. It checks acquisition (358), release and turn-in. The first and repeat slots were 0/2 for 17346, 0/1 for 11080, 3/4 for 12291, 0/2 for 18962 and 0/0 for 15767. Each Core character acquired its required item and reached receipt. Optional loot and gold were unnecessary to decide these failures. No rate or optional loot parity is inferred.

The strict verdict includes [SMSG_PARTYKILLLOG](https://github.com/vmangos/core/blob/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/game/Objects/Unit.cpp#L1020) after the supplied finisher. The first reference GUIDs appear in the results. Both recordings link the killer to the character and the victim to the hit and instant kill. Core omitted 501. The secondary column removes only this packet from the same comparison. All five still fail. When the victim stops attacking the player, [GetHealth() == 0](https://github.com/vmangos/core/blob/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/game/Objects/Unit.cpp#L2347) sets [the last word in 324](https://github.com/vmangos/core/blob/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/game/Server/Packets/Combat.cpp#L80) to 1. Core sent 0.

For 8333 all four sources of 20513 have static flag 32. The [Wind Stone script](https://github.com/vmangos/core/blob/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/scripts/kalimdor/silithus/silithus.cpp#L131) removes immunity and assigns the loot recipient after eight seconds. The direct spawn, direct spell, channel, longer observation and Silithus location attempts did not establish that path. The blocked row preserves the original draw.

## Kill credit

A single cast at each living target replaced the unsuccessful area casts. The adapter spaced the requests and placed fixtures far enough apart to survive the entire sequence. Both references and Core gave the full sequence of [409 counters](https://github.com/vmangos/core/blob/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/game/Objects/Player.cpp#L14479) and the receipt in each case.

| Quest | Target entry and count |
| --- | --- |
| 245 | 539 × 15 |
| 7828 | 2926 × 15, 2925 × 15 |
| 5535 | 6116 × 6, 6117 × 6 |
| 2980 | 5236 × 10, 5240 × 10, 5234 × 5 |

The same 501 and 324 differences apply. None of the nine completed death recipes fails solely because of 501. The [preflight evidence](preflight.tsv) hashes filtered world rows as sorted compact JSON objects with sorted keys, ASCII escaping and a newline after each row.

## Reward checks and setup history

The [setup ledger](setup.tsv) retains unsuccessful or incomplete Core fixtures separately. In particular, the loader now submits the complete script catalogue after its dependencies.

* The inventory difference in 8235 follows the supplied starter row for 100 throwing knives. The reference [equips the whole stack](https://github.com/vmangos/core/blob/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/game/Objects/Player.cpp#L617). Core equipped one and stored 99 in a separate stack. Both consumed ten fragments. The additional stack shifts the actual backpack slot cleared during payment.
* For 5236 both versions cast Power Word: Fortitude twice. The reference kept the 54-stamina effect and sent [one duration update](https://github.com/vmangos/core/blob/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/game/Spells/SpellAuras.cpp#L7570). Core replaced it with the 43-stamina effect. The initial aura slot and absolute health differed at login, so neither decides this result.
* Two passes have unchecked roll rates. Quests 286 and 8822 award 75 standing with faction 72 to a human with Diplomacy. The [rounding rule](https://github.com/vmangos/core/blob/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/game/Objects/Player.cpp#L6351) admits 82 and 83 for 82.5. The results give all draws. The warrior in 8822 also received a background energy tick in the references. The energy field started below maximum there and at maximum on Core. The signet payment and reputation reward do not use energy.

## Object interaction

* For 498 the harness resolves each key from the player's actual inventory and sends the corresponding packed object GUID. Both keys yielded credit. The reference [uses the item GUID and preserves the request target in 305](https://github.com/vmangos/core/blob/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/game/Spells/Spell.cpp#L4510). Core reported the player and an empty target mask.
* For 4288 the interaction requires both opening the Western Pylon and selecting its option. The corrected seed binds condition 987, menu 2179, script 2179 and destination menu 2182.
* For 957 both openings include item 5338 and object 16393. Both reference uses [award credit](https://github.com/vmangos/core/blob/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/game/Objects/GameObject.cpp#L1590). The incomplete seed and the seed with the quest gate both lacked the credit on Core.

## Turn-in targets

Quest 95 starts at NPC 311 and ends at object 59. Its offer of 230 required the object's separate start relation. Quest 8930 starts staged with the source item. With aura 27614 on NPC 16016, both servers first showed the ghost at the reveal checkpoint and both paid the reward. The same item identity difference as in 498 occurs at spell start.

## Escorts

Mist starts with sentinel 3519 within the ten-yard event condition. The player accepts the timed quest. Script 93801 schedules command 7 at one second. [Event credit](https://github.com/vmangos/core/blob/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/game/Objects/Player.cpp#L14326) reached Core 882 ms later than the slower reference, outside the 100 ms tolerance. The discrepancy precedes the scripted departure. The absolute quest deadline depends on the server clock and does not decide the result.

Homeward Bound requires [the ambush at waypoint 15 and credit at 27](https://github.com/vmangos/core/blob/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/scripts/kalimdor/thousand_needles/thousand_needles.cpp#L168). The first and last waypoints differ by 265 yards in x alone. The escort [resets when the player falls behind](https://github.com/vmangos/core/blob/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/game/AI/ScriptedEscortAI.cpp#L266). The stationary setup cannot follow a route that pauses for combat. The real turn-in NPC is another 281 yards south of the last waypoint. Schema 3 also limits creature placement to 100 yards from the opening character. Neither staging completion nor placing the NPC at the start would exercise this route.

## Scripted encounters

The [item identity check](https://github.com/vmangos/core/blob/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/game/Spells/Spell.cpp#L4510) also settles 6085 and 6002. In both runs of each quest the reference used the GUID of the actual rod or dust. Core used the caster's GUID. For 6085 the final fixture includes the tameable flag and the item target restriction to 1196.

For 6002 the ritual at the Moonkin Stone summoned Lunaclaw, whose live GUID determined the target of 18761. Both reference captures continued through the spirit's gossip, event credit and payment. Core observations end after the kill because no spirit was available to address. The earlier item and death packets suffice to decide both verdicts. Across all ten quests using 18761, none changes verdict when excluding 501. No comparison depends on the probability of a loot roll.

For 1324 the quest fixture can stage incomplete or complete status. It cannot mark prerequisite 1266 rewarded. The [quest command](https://github.com/vmangos/core/blob/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/game/Commands/CharacterCommands.cpp#L5076) passes a null giver, skipping the [acceptance path](https://github.com/vmangos/core/blob/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/game/Objects/Player.cpp#L12876) that must start map event 1324 and direct sentries 303721 and 303722 to attack. Isolated spawns receive different GUIDs. Event 496602 checks Hendel's health at 30 percent. Success script 132401 summons 4967 and schedules credit after 21 seconds. Giving credit or spawning the turn-in NPC would skip the encounter. The preflight table binds those dependencies to the world snapshot.

These groups were selected for earlier setup problems. Their counts feed the frozen 100-quest ledger. They do not form an independent random sample.
