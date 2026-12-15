# Confirmed differences on Core 1263a9aefff4a01265a23b80bc06f78b8675cebc

## Seated casts

vMaNGOS [Spell.cpp lines 5307–5309](https://github.com/vmangos/core/blob/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/game/Spells/Spell.cpp#L5307-L5309) rejects non-triggered casts while seated unless the spell permits sitting. The [prepare path](https://github.com/vmangos/core/blob/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/game/Spells/Spell.cpp#L3403-L3411) sends the failure before starting the spell.

| Draw | Spell | Checkpoint and field | Reference | Core |
| --- | --- | --- | --- | --- |
| 2 | 8004 Lesser Healing Wave | refuse_seated, SMSG_CAST_RESULT (304) result and reason | 2 and 62, no start | Missing refusal, SMSG_SPELL_START (305) instead |
| 2 | 8004 Lesser Healing Wave | cast, SMSG_UPDATE_OBJECT (169) field_23, mana | 2440 | 2335 |

Both sides acknowledged sitting. Core completed the seated cast during the stand checkpoint. The player paid the 105 mana cost twice. The two reference captures first differed only in the legal noncritical heal amounts 193 and 191. The amount varies independently of the refusal.

## Other seated casts

Both references rejected each seated request before the positive action. The comparison is decided by that deterministic refusal. Hunter hit rolls and subsequent enemy actions do not enter this decision.

| Draw | Spell | Reference and Core |
| --- | --- | --- |
| 1 | 20914 Blessing of Sanctuary | Seated SMSG_CAST_RESULT (304) result 2 reason 62 expected, got result 0 without a reason. Spell.cpp:5307–5309. |
| 3 | 14290 Multi-Shot | Seated SMSG_CAST_RESULT (304) result 2 reason 62 expected, got result 0 without a reason. Spell.cpp:5307–5309. |
| 6 | 15632 Distracting Shot | Seated SMSG_CAST_RESULT (304) result 2 reason 62 expected, got result 0 without a reason. Spell.cpp:5307–5309. |
| 15 | 14283 Arcane Shot | Seated SMSG_CAST_RESULT (304) result 2 reason 62 expected, got result 0 without a reason. Spell.cpp:5307–5309. |
| 25 | 19740 Blessing of Might | Seated SMSG_CAST_RESULT (304) result 2 reason 62 expected, got result 0 without a reason. Spell.cpp:5307–5309. |
| 78 | 1244 Power Word: Fortitude | Seated SMSG_CAST_RESULT (304) result 2 reason 62 expected, got result 0 without a reason. Spell.cpp:5307–5309. |

## Item casts identify the character as the item

The first GUID in [spell start](https://github.com/vmangos/core/blob/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/game/Spells/Spell.cpp#L4510-L4516) and [spell go](https://github.com/vmangos/core/blob/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/game/Spells/Spell.cpp#L4544-L4550) identifies the item. The unit GUID separately identifies the caster. The invalid spell slot refusal binds the item on each side before the valid cast. Mapping both the player and item to one GUID violates consistent renaming.

| Draw | Spell | Reference and Core |
| --- | --- | --- |
| 7 | 25974 Deadly Poison | SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) cast_item expected item 4611686018427387954 (Core item 4611686018427387915), got caster 2. Spell.cpp:4511,4545. |
| 9 | 2555 Recipe: Cooked Crab Claw | SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) cast_item expected item 4611686018427387978 (Core item 4611686018427387914), got caster 2. Spell.cpp:4511,4545. |
| 13 | 16695 Plans: Runic Plate Shoulders | SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) cast_item expected item 4611686018427387956 (Core item 4611686018427387914), got caster 2. Spell.cpp:4511,4545. |
| 17 | 15866 Recipe: Mystery Stew | SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) cast_item expected item 4611686018427387939 (Core item 4611686018427387914), got caster 2. Spell.cpp:4511,4545. |
| 19 | 2553 Recipe: Goretusk Liver Pie | SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) cast_item expected item 4611686018427387977 (Core item 4611686018427387914), got caster 2. Spell.cpp:4511,4545. |
| 29 | 10717 Summon Crimson Snake | SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) cast_item expected item 4611686018427387987 (Core item 4611686018427387914), got caster 2. Spell.cpp:4511,4545. |
| 38 | 8117 Agility | SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) cast_item expected item 4611686018427387919 (Core item 4611686018427387914), got caster 2. Spell.cpp:4511,4545. |
| 40 | 3383 Recipe: Barbecued Buzzard Wing | SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) cast_item expected item 4611686018427387941 (Core item 4611686018427387914), got caster 2. Spell.cpp:4511,4545. |
| 41 | 15975 Plans: Searing Golden Blade | SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) cast_item expected item 4611686018427387957 (Core item 4611686018427387914), got caster 2. Spell.cpp:4511,4545. |
| 43 | 13484 Plant Gor'tesh Head | SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) cast_item expected item 4611686018427387999 (Core item 4611686018427387914), got caster 2. Spell.cpp:4511,4545. |

## Creature tracking

[HandleAuraTrackCreatures](https://github.com/vmangos/core/blob/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/game/Spells/SpellAuras.cpp#L2918-L2920) changes the tracking mask. Both spells have aura type 44 with misc values 1 and 5.

| Draw | Spell | Reference and Core |
| --- | --- | --- |
| 10 | 19882 Track Giants | SMSG_UPDATE_OBJECT (169) field_1104 expected 1 then 16, absent both times. Aura 19882 should replace 1494 in field_47, Core adds field_48. SpellAuras.cpp:2918–2920. |

## Craft duration and reagent consumption

Both references agree on duration, destroyed reagent entries, output and refusal. At skill 300 [GetSpellRank](https://github.com/vmangos/core/blob/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/game/Objects/Player.cpp#L20524-L20533) returns the profession rank. [GetCastTime](https://github.com/vmangos/core/blob/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/game/Spells/SpellEntry.cpp#L483-L485) applies the rank term and lower bound. Core [imports the base](https://github.com/LyraCoreProject/LyraCore/blob/1263a9aefff4a01265a23b80bc06f78b8675cebc/importer/src/spell.rs#L969-L974). The reference also [takes reagents before success](https://github.com/vmangos/core/blob/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/game/Spells/Spell.cpp#L3717-L3720) and [destroys their stacks](https://github.com/vmangos/core/blob/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/game/Spells/Spell.cpp#L5125).

| Draw | Spell | Reference and Core |
| --- | --- | --- |
| 16 | 3947 Crafted Solid Shot | SMSG_SPELL_START (305) duration expected 3000 ms at skill 300, got 5125 ms. SpellEntry.cpp:483–485. Reagent destroys (170) precede result (304), Core sends them after go (306). Spell.cpp:3717–3720. |
| 18 | 9970 Heavy Mithril Helm | SMSG_SPELL_START (305) duration expected 30000 ms at skill 300, got 60000 ms. SpellEntry.cpp:483–485. Reagent destroys (170) precede result (304), Core sends them after go (306). Spell.cpp:3717–3720. |
| 26 | 2667 Runed Copper Breastplate | SMSG_SPELL_START (305) duration expected 5000 ms at skill 300, got 12500 ms. SpellEntry.cpp:483–485. Reagent destroys (170) precede result (304), Core sends them after go (306). Spell.cpp:3717–3720. |
| 27 | 18422 Cloak of Fire | SMSG_SPELL_START (305) duration expected 30000 ms at skill 300, got 60000 ms. SpellEntry.cpp:483–485. Reagent destroys (170) precede result (304), Core sends them after go (306). Spell.cpp:3717–3720. |
| 28 | 18560 Mooncloth | SMSG_SPELL_START (305) duration expected 30000 ms at skill 300, got 60000 ms. SpellEntry.cpp:483–485. Reagent destroys (170) precede result (304), Core sends them after go (306). Spell.cpp:3717–3720. |
| 33 | 10013 Ebon Shiv | SMSG_SPELL_START (305) duration expected 30000 ms at skill 300, got 60000 ms. SpellEntry.cpp:483–485. Reagent destroys (170) precede result (304), Core sends them after go (306). Spell.cpp:3717–3720. |
| 34 | 15296 Dark Iron Plate | SMSG_SPELL_START (305) duration expected 15000 ms at skill 300, got 45000 ms. SpellEntry.cpp:483–485. Reagent destroys (170) precede result (304), Core sends them after go (306). Spell.cpp:3717–3720. |
| 36 | 18441 Ghostweave Pants | SMSG_SPELL_START (305) duration expected 30000 ms at skill 300, got 60000 ms. SpellEntry.cpp:483–485. Reagent destroys (170) precede result (304), Core sends them after go (306). Spell.cpp:3717–3720. |
| 37 | 19669 Arcanite Skeleton Key | SMSG_SPELL_START (305) duration expected 4000 ms at skill 300, got 8000 ms. SpellEntry.cpp:483–485. Reagent destroys (170) precede result (304), Core sends them after go (306). Spell.cpp:3717–3720. |
| 39 | 2394 Blue Linen Shirt | SMSG_SPELL_START (305) duration expected 3000 ms at skill 300, got 5125 ms. SpellEntry.cpp:483–485. Reagent destroys (170) precede result (304), Core sends them after go (306). Spell.cpp:3717–3720. |
| 42 | 10630 Gauntlets of the Sea | SMSG_SPELL_START (305) duration expected 30000 ms at skill 300, got 60000 ms. SpellEntry.cpp:483–485. Reagent destroys (170) precede result (304), Core sends them after go (306). Spell.cpp:3717–3720. |

## Other

| Draw | Spell | Reference and Core |
| --- | --- | --- |
| 22 | 17432 Opening Stratholme Postbox | SMSG_CAST_RESULT (304) result expected 0 on postbox 176346 with key 13302, Core returned 2 reason 10. Both references hit the object and executed effect 59. Spell.cpp:3720 and SpellEffects.cpp:2100–2116. |

## Agility and armor

Draw 38 (8117) also fails Core's client view consistency check. In both references SMSG_UPDATE_OBJECT (169) increases agility (field_151) from 80 to 93 and armor (field_155) from 167 to 193, then restores both when the effect ends. Core updates agility but sends no armor change. Its fresh projection contains 193 while the client still has 167. [Player::UpdateArmor](https://github.com/vmangos/core/blob/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/game/StatSystem.cpp#L128-L145) adds two armor per point of agility. This is a second symptom for one draw and contributes no extra failure.

### Opening and object seed corrections

Draw 38 retains the incorrect cast item, absent SMSG_CAST_RESULT (304) success and missing armor change. The Warrior fixture lacked form 17 and Battle Stance 2457. Its first free aura slot differed at login. The slot and packed update differences are withdrawn. SMSG_WEATHER (756) is incidental random weather.

Draw 43 retains the incorrect cast item and the target differences. [Spell.cpp lines 4510–4568](https://github.com/vmangos/core/blob/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/game/Spells/Spell.cpp#L4510-L4568) serializes the target and spell results. SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) each expected target mask 2048 and object GUID 17370386461219423156. Core sent mask 0 and omitted the object. The first hit on 306 was that same object in both references and player 2 in Core. The seed lacked the script start for object 160840 and quest 3825 and supplied zero for both template data fields. The pinned importer also emits zeros in those two template fields. The missing script start carries event 3561 and quest 3825. Object activation and opcode 533 differences are withdrawn. The malformed 588 is a decoder observation.

## Crimson Snake setup correction

Draw 29 (10717) remains a mismatch. In both references SMSG_SPELL_GO (306) includes destination coordinates and target flags 64. Core omits the destination and writes 0. The item GUID error also stands. See [the target copy](https://github.com/vmangos/core/blob/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/game/Spells/Spell.cpp#L4555).

The first replay seeded effect 68 but omitted creature template 7567. I withdraw attribution of the missing summon creation, movement, speed and execution messages (169, 221, 766, 588) to Core. The raw comparison still lists those observations to preserve the first replay. They provide no evidence for or against the implementation of the summon itself.
