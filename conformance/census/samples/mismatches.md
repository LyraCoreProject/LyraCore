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
| 4 | 4987 Cleanse | Seated SMSG_CAST_RESULT (304) result 2 reason 62 expected, got result 0 without a reason. Spell.cpp:5307–5309. |
| 6 | 15632 Distracting Shot | Seated SMSG_CAST_RESULT (304) result 2 reason 62 expected, got result 0 without a reason. Spell.cpp:5307–5309. |
| 12 | 691 Summon Felhunter | Seated 691 expected SMSG_CAST_RESULT (304) result 2 reason 62. Core begins 305 and only reports interruption (35) in the next step, then succeeds. Spell.cpp:5307–5309. |
| 15 | 14283 Arcane Shot | Seated SMSG_CAST_RESULT (304) result 2 reason 62 expected, got result 0 without a reason. Spell.cpp:5307–5309. |
| 25 | 19740 Blessing of Might | Seated SMSG_CAST_RESULT (304) result 2 reason 62 expected, got result 0 without a reason. Spell.cpp:5307–5309. |
| 64 | 9472 Flash Heal | Seated Flash Heal expected 304 result 2 reason 62. Core starts 305 and completes 306 during stand with no refusal. Spell.cpp:5307–5309. |
| 68 | 9785 Blacksmithing | Seated SMSG_CAST_RESULT (304) result 2 reason 62 expected, got result 0 without a reason. Spell.cpp:5307–5309. |
| 76 | 6129 Conjure Food | Seated Conjure Food expected 304 result 2 reason 62, got a start (305) then an interruption (304 reason 35) at the standing cast. Spell.cpp:5307–5309. |
| 78 | 1244 Power Word: Fortitude | Seated SMSG_CAST_RESULT (304) result 2 reason 62 expected, got result 0 without a reason. Spell.cpp:5307–5309. |
| 79 | 10201 Arcane Explosion | Seated SMSG_CAST_RESULT (304) result 2 reason 62 expected, got result 0 without a reason. Spell.cpp:5307–5309. |
| 93 | 14752 Divine Spirit | Seated SMSG_CAST_RESULT (304) result 2 reason 62 expected, got result 0 without a reason. Spell.cpp:5307–5309. |
| 100 | 10600 Nature Resistance Totem | Seated SMSG_CAST_RESULT (304) result 2 reason 62 expected, got result 0 without a reason. Spell.cpp:5307–5309. |

## Item casts identify the character as the item

The first GUID in [spell start](https://github.com/vmangos/core/blob/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/game/Spells/Spell.cpp#L4510-L4516) and [spell go](https://github.com/vmangos/core/blob/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/game/Spells/Spell.cpp#L4544-L4550) identifies the item. The unit GUID separately identifies the caster. The invalid spell slot refusal binds the item on each side before the valid cast. Mapping both the player and item to one GUID violates consistent renaming.

| Draw | Spell | Reference and Core |
| --- | --- | --- |
| 5 | 24696 Summon Murky | SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) cast_item expected item 4611686018427387926 (Core item 4611686018427387914), got caster 2. Spell.cpp:4511,4545. |
| 7 | 25974 Deadly Poison | SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) cast_item expected item 4611686018427387954 (Core item 4611686018427387915), got caster 2. Spell.cpp:4511,4545. |
| 8 | 18234 Food | SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) cast_item expected item 4611686018427387942 (Core item 4611686018427387914), got caster 2. Spell.cpp:4511,4545. |
| 9 | 2555 Recipe: Cooked Crab Claw | SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) cast_item expected item 4611686018427387978 (Core item 4611686018427387914), got caster 2. Spell.cpp:4511,4545. |
| 11 | 18397 Filling | SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) cast_item expected item 4611686018427387958 (Core item 4611686018427387914), got caster 2. Spell.cpp:4511,4545. Product 14339 in 358 expected slot 26 before input destruction, got slot 25 after destruction. SpellEffects.cpp:1965 and Spell.cpp:3878. |
| 13 | 16695 Plans: Runic Plate Shoulders | SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) cast_item expected item 4611686018427387956 (Core item 4611686018427387914), got caster 2. Spell.cpp:4511,4545. |
| 17 | 15866 Recipe: Mystery Stew | SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) cast_item expected item 4611686018427387939 (Core item 4611686018427387914), got caster 2. Spell.cpp:4511,4545. |
| 19 | 2553 Recipe: Goretusk Liver Pie | SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) cast_item expected item 4611686018427387977 (Core item 4611686018427387914), got caster 2. Spell.cpp:4511,4545. |
| 23 | 23469 Minor Healthstone | SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) cast_item expected item 4611686018427387933 (Core item 4611686018427387914), got caster 2. Spell.cpp:4511,4545. |
| 29 | 10717 Summon Crimson Snake | SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) cast_item expected item 4611686018427387987 (Core item 4611686018427387914), got caster 2. Spell.cpp:4511,4545. |
| 38 | 8117 Agility | SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) cast_item expected item 4611686018427387919 (Core item 4611686018427387914), got caster 2. Spell.cpp:4511,4545. |
| 40 | 3383 Recipe: Barbecued Buzzard Wing | SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) cast_item expected item 4611686018427387941 (Core item 4611686018427387914), got caster 2. Spell.cpp:4511,4545. |
| 41 | 15975 Plans: Searing Golden Blade | SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) cast_item expected item 4611686018427387957 (Core item 4611686018427387914), got caster 2. Spell.cpp:4511,4545. |
| 43 | 13484 Plant Gor'tesh Head | SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) cast_item expected item 4611686018427387999 (Core item 4611686018427387914), got caster 2. Spell.cpp:4511,4545. |
| 46 | 23679 Elementals Deck | SMSG_SPELL_START (305) cast_item expected item 4611686018427387926 (Core item 4611686018427387914), got caster 2. Go (306) correctly identifies the caster after reagent consumption. Spell.cpp:4511,4545. |
| 47 | 24245 String Together Heads | SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) cast_item expected item 4611686018427387958 (Core item 4611686018427387914), got caster 2. Spell.cpp:4511,4545. |
| 49 | 20427 Devour Magic | SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) cast_item expected item 4611686018427387987 (Core item 4611686018427387915), got caster 2. Spell.cpp:4511,4545. |
| 55 | 26439 Schematic: Large Green Rocket Cluster | SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) cast_item expected item 4611686018427387999 (Core item 4611686018427387914), got caster 2. Spell.cpp:4511,4545. |
| 56 | 19157 Pattern: Green Dragonscale Breastplate | SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) cast_item expected item 4611686018427387973 (Core item 4611686018427387914), got caster 2. Spell.cpp:4511,4545. |
| 57 | 19187 Pattern: Wicked Leather Headband | SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) cast_item expected item 4611686018427387919 (Core item 4611686018427387914), got caster 2. Spell.cpp:4511,4545. |
| 58 | 20069 Formula: Enchant Shield - Greater Stamina | SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) cast_item expected item 4611686018427387935 (Core item 4611686018427387914), got caster 2. Spell.cpp:4511,4545. |
| 61 | 21944 Pattern: Gloves of the Greatfather | SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) cast_item expected item 4611686018427387983 (Core item 4611686018427387914), got caster 2. Spell.cpp:4511,4545. |
| 62 | 18563 Ritual: Mooncloth | SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) cast_item expected item 4611686018427387999 (Core item 4611686018427387914), got caster 2. Spell.cpp:4511,4545. |
| 63 | 23248 Great Gray Kodo | SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) cast_item expected item 4611686018427387917 (Core item 4611686018427387912), got caster 2. Spell.cpp:4511,4545. |
| 71 | 11349 Armor | SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) cast_item expected item 4611686018427387919 (Core item 4611686018427387914), got caster 2. Spell.cpp:4511,4545. |
| 75 | 21149 Egg Nog | SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) cast_item expected item 4611686018427387931 (Core item 4611686018427387914), got caster 2. Spell.cpp:4511,4545. |
| 77 | 20269 Enchanted Gaea Seed | SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) cast_item expected item 4611686018427387937 (Core item 4611686018427387914), got caster 2. Spell.cpp:4511,4545. |
| 82 | 26677 Cure Poison | SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) cast_item expected item 4611686018427387963 (Core item 4611686018427387914), got caster 2. Spell.cpp:4511,4545. |
| 84 | 26265 Create Elune Stone | SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) cast_item expected item 4611686018427387927 (Core item 4611686018427387914), got caster 2. Spell.cpp:4511,4545. |
| 85 | 1123 Ritual of Doom | SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) cast_item expected item 4611686018427387948 (Core item 4611686018427387915), got caster 2. Spell.cpp:4511,4545. |
| 87 | 23712 Pattern: Dawn Treaders | SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) cast_item expected item 4611686018427387985 (Core item 4611686018427387914), got caster 2. Spell.cpp:4511,4545. |
| 94 | 20431 Tainted Blood | SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) cast_item expected item 4611686018427388016 (Core item 4611686018427387915), got caster 2. Spell.cpp:4511,4545. |
| 96 | 23246 Purple Skeletal Warhorse | SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) cast_item expected item 4611686018427387919 (Core item 4611686018427387914), got caster 2. Spell.cpp:4511,4545. |
| 97 | 18497 Pattern: Runecloth Boots | SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) cast_item expected item 4611686018427387935 (Core item 4611686018427387914), got caster 2. Spell.cpp:4511,4545. |
| 98 | 7931 Heavy Silk Bandage | SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) cast_item expected item 4611686018427387951 (Core item 4611686018427387914), got caster 2. Spell.cpp:4511,4545. |
| 99 | 20709 Arcanite Skeleton Key | SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) cast_item expected key 4611686018427387919 (Core item 4611686018427387914), got caster 2. Item target mask 16 becomes 0. Both references open the target box (352). Spell.cpp:4511,4545,4555. |

## Creature tracking

[HandleAuraTrackCreatures](https://github.com/vmangos/core/blob/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/game/Spells/SpellAuras.cpp#L2918-L2920) changes the tracking mask. Both spells have aura type 44 with misc values 1 and 5.

| Draw | Spell | Reference and Core |
| --- | --- | --- |
| 10 | 19882 Track Giants | SMSG_UPDATE_OBJECT (169) field_1104 expected 1 then 16, absent both times. Aura 19882 should replace 1494 in field_47, Core adds field_48. SpellAuras.cpp:2918–2920. |
| 54 | 19878 Track Demons | SMSG_UPDATE_OBJECT (169) field_1104 expected 1 then 4, absent both times. SpellAuras.cpp:2918–2920. |

## Craft duration and reagent consumption

Both references agree on duration, destroyed reagent entries, output and refusal. At skill 300 [GetSpellRank](https://github.com/vmangos/core/blob/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/game/Objects/Player.cpp#L20524-L20533) returns the profession rank. [GetCastTime](https://github.com/vmangos/core/blob/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/game/Spells/SpellEntry.cpp#L483-L485) applies the rank term and lower bound. Core [imports the base](https://github.com/LyraCoreProject/LyraCore/blob/1263a9aefff4a01265a23b80bc06f78b8675cebc/importer/src/spell.rs#L969-L974). The reference also [takes reagents before success](https://github.com/vmangos/core/blob/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/game/Spells/Spell.cpp#L3717-L3720) and [destroys their stacks](https://github.com/vmangos/core/blob/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/game/Spells/Spell.cpp#L5125).

| Draw | Spell | Reference and Core |
| --- | --- | --- |
| 16 | 3947 Crafted Solid Shot | SMSG_SPELL_START (305) duration expected 3000 ms at skill 300, got 5125 ms. SpellEntry.cpp:483–485. Reagent destroys (170) precede result (304), Core sends them after go (306). Spell.cpp:3717–3720. |
| 18 | 9970 Heavy Mithril Helm | SMSG_SPELL_START (305) duration expected 30000 ms at skill 300, got 60000 ms. SpellEntry.cpp:483–485. Reagent destroys (170) precede result (304), Core sends them after go (306). Spell.cpp:3717–3720. |
| 20 | 15294 Dark Iron Sunderer | SMSG_SPELL_START (305) duration expected 15000 ms at skill 300, got 45000 ms. SpellEntry.cpp:483–485. Reagent destroys (170) precede result (304), Core sends them after go (306). Spell.cpp:3717–3720. |
| 26 | 2667 Runed Copper Breastplate | SMSG_SPELL_START (305) duration expected 5000 ms at skill 300, got 12500 ms. SpellEntry.cpp:483–485. Reagent destroys (170) precede result (304), Core sends them after go (306). Spell.cpp:3717–3720. |
| 27 | 18422 Cloak of Fire | SMSG_SPELL_START (305) duration expected 30000 ms at skill 300, got 60000 ms. SpellEntry.cpp:483–485. Reagent destroys (170) precede result (304), Core sends them after go (306). Spell.cpp:3717–3720. |
| 28 | 18560 Mooncloth | SMSG_SPELL_START (305) duration expected 30000 ms at skill 300, got 60000 ms. SpellEntry.cpp:483–485. Reagent destroys (170) precede result (304), Core sends them after go (306). Spell.cpp:3717–3720. |
| 33 | 10013 Ebon Shiv | SMSG_SPELL_START (305) duration expected 30000 ms at skill 300, got 60000 ms. SpellEntry.cpp:483–485. Reagent destroys (170) precede result (304), Core sends them after go (306). Spell.cpp:3717–3720. |
| 34 | 15296 Dark Iron Plate | SMSG_SPELL_START (305) duration expected 15000 ms at skill 300, got 45000 ms. SpellEntry.cpp:483–485. Reagent destroys (170) precede result (304), Core sends them after go (306). Spell.cpp:3717–3720. |
| 36 | 18441 Ghostweave Pants | SMSG_SPELL_START (305) duration expected 30000 ms at skill 300, got 60000 ms. SpellEntry.cpp:483–485. Reagent destroys (170) precede result (304), Core sends them after go (306). Spell.cpp:3717–3720. |
| 37 | 19669 Arcanite Skeleton Key | SMSG_SPELL_START (305) duration expected 4000 ms at skill 300, got 8000 ms. SpellEntry.cpp:483–485. Reagent destroys (170) precede result (304), Core sends them after go (306). Spell.cpp:3717–3720. |
| 39 | 2394 Blue Linen Shirt | SMSG_SPELL_START (305) duration expected 3000 ms at skill 300, got 5125 ms. SpellEntry.cpp:483–485. Reagent destroys (170) precede result (304), Core sends them after go (306). Spell.cpp:3717–3720. |
| 42 | 10630 Gauntlets of the Sea | SMSG_SPELL_START (305) duration expected 30000 ms at skill 300, got 60000 ms. SpellEntry.cpp:483–485. Reagent destroys (170) precede result (304), Core sends them after go (306). Spell.cpp:3717–3720. |
| 50 | 3761 Fine Leather Tunic | SMSG_SPELL_START (305) duration expected 5000 ms at skill 300, got 12500 ms. SpellEntry.cpp:483–485. Reagent destroys (170) precede result (304), Core sends them after go (306). Spell.cpp:3717–3720. |
| 52 | 3977 Crude Scope | SMSG_SPELL_START (305) duration expected 4000 ms at skill 300, got 8000 ms. SpellEntry.cpp:483–485. Reagent destroys (170) precede result (304), Core sends them after go (306). Spell.cpp:3717–3720. |
| 53 | 18439 Brightcloth Pants | SMSG_SPELL_START (305) duration expected 30000 ms at skill 300, got 60000 ms. SpellEntry.cpp:483–485. Reagent destroys (170) precede result (304), Core sends them after go (306). Spell.cpp:3717–3720. |
| 60 | 18452 Mooncloth Circlet | SMSG_SPELL_START (305) duration expected 30000 ms at skill 300, got 60000 ms. SpellEntry.cpp:483–485. Reagent destroys (170) precede result (304), Core sends them after go (306). Spell.cpp:3717–3720. |
| 65 | 2169 Dark Leather Tunic | SMSG_SPELL_START (305) duration expected 5000 ms at skill 300, got 12500 ms. SpellEntry.cpp:483–485. Reagent destroys (170) precede result (304), Core sends them after go (306). Spell.cpp:3717–3720. |
| 67 | 15255 Mechanical Repair Kit | SMSG_SPELL_START (305) duration expected 4000 ms at skill 300, got 8000 ms. SpellEntry.cpp:483–485. Reagent destroys (170) precede result (304), Core sends them after go (306). Spell.cpp:3717–3720. |
| 69 | 26407 Festive Red Pant Suit | SMSG_SPELL_START (305) duration expected 15000 ms at skill 300, got 45000 ms. SpellEntry.cpp:483–485. Reagent destroys (170) precede result (304), Core sends them after go (306). Spell.cpp:3717–3720. |
| 73 | 26427 Large Green Rocket Cluster | SMSG_SPELL_START (305) duration expected 3000 ms at skill 300, got 5125 ms. SpellEntry.cpp:483–485. Reagent destroys (170) precede result (304), Core sends them after go (306). Spell.cpp:3717–3720. |
| 74 | 9933 Heavy Mithril Pants | SMSG_SPELL_START (305) duration expected 30000 ms at skill 300, got 60000 ms. SpellEntry.cpp:483–485. Reagent destroys (170) precede result (304), Core sends them after go (306). Spell.cpp:3717–3720. |
| 86 | 13554 Serpent Sting | Serpent Sting 13554 expected 305 duration 0 and immediate 306, got 500 ms for both. SpellCastTimes row 18 is −1000000 before the ranged addition and final clamp. SpellEntry.cpp:483–484,511–514. |
| 88 | 10005 Dazzling Mithril Rapier | SMSG_SPELL_START (305) duration expected 30000 ms at skill 300, got 60000 ms. SpellEntry.cpp:483–485. Reagent destroys (170) precede result (304), Core sends them after go (306). Spell.cpp:3717–3720. |
| 89 | 3502 Green Iron Helm | SMSG_SPELL_START (305) duration expected 10000 ms at skill 300, got 25000 ms. SpellEntry.cpp:483–485. Reagent destroys (170) precede result (304), Core sends them after go (306). Spell.cpp:3717–3720. |
| 90 | 12083 Stormcloth Headband | SMSG_SPELL_START (305) duration expected 30000 ms at skill 300, got 60000 ms. SpellEntry.cpp:483–485. Reagent destroys (170) precede result (304), Core sends them after go (306). Spell.cpp:3717–3720. |
| 91 | 9972 Ornate Mithril Breastplate | SMSG_SPELL_START (305) duration expected 30000 ms at skill 300, got 60000 ms. SpellEntry.cpp:483–485. Reagent destroys (170) precede result (304), Core sends them after go (306). Spell.cpp:3717–3720. |
| 92 | 8334 Practice Lock | SMSG_SPELL_START (305) duration expected 4000 ms at skill 300, got 8000 ms. SpellEntry.cpp:483–485. Reagent destroys (170) precede result (304), Core sends them after go (306). Spell.cpp:3717–3720. |

## Hunter starter inventory

| Draw | Spell | Reference and Core |
| --- | --- | --- |
| 21 | 24352 Devilsaur Fury | Opening 169 expected quiver 2101 in bag slot 19, got backpack 24. Ammo 2512 occupies 25. Slot 26 expected 19991, got 117. 19991 is in 28. Equip fails and spell 24352 never starts. Player.cpp:540–575. |
| 35 | 19699 Tame Nightsaber Stalker | Opening 169 expected quiver 2101 in bag slot 19, got backpack 24. Ammo 2512 occupies 25. Slot 26 expected 15922, got 117. 15922 is in 28. The request casts food spell 433 instead of 19699. Player.cpp:540–575. |

## Other

| Draw | Spell | Reference and Core |
| --- | --- | --- |
| 22 | 17432 Opening Stratholme Postbox | SMSG_CAST_RESULT (304) result expected 0 on postbox 176346 with key 13302, Core returned 2 reason 10. Both references hit the object and executed effect 59. Spell.cpp:3720 and SpellEffects.cpp:2100–2116. |
| 30 | 6390 Stoneclaw Totem | SMSG_SPELL_GO (306) targets.flags expected 64 with destination, got 0 without destination. Spell.cpp:4555. Both cooldown refusals agree. |
| 31 | 6364 Searing Totem | SMSG_SPELL_GO (306) targets.flags expected 64 with destination, got 0 without destination. Spell.cpp:4555. Both cooldown refusals agree. |
| 44 | 6805 Dousing | Dousing 6805 expected start 305 on object 20807 and 304 result 0, got no start and 304 result 2 reason 10. Lock 98 needs item 5868. Spell.cpp:5968–6045. |
| 45 | 20282 Judgement of Righteousness | Judgement 20271 without a seal expected 304 result 2 reason 18, got 0. With the seal, Core returns 60 on cooldown. Spell.cpp:5392–5393. |
| 48 | 5246 Intimidating Shout | Use 5633 expected 306 spell 6613 before Intimidating Shout, got 274 without go. Then 5246 returns 304 reason 77 instead of success. SpellHandler.cpp:139. |
| 51 | 6780 Wrath | Wrath 6780 launch expected 169 player field_46 to gain 524288 within 100 ms of 306 (5 and 4 ms), got it after 200 ms. Spell.cpp:3782 and Unit.cpp:5929. |
| 59 | 8972 Maul | Maul 8972 expected SMSG_SPELL_START (305) once before the queued swing, got none. Both sides send 306 at the swing. Spell.cpp:3490,4492. |
| 66 | 18809 Pyroblast | Creature 1813 casts 17052. Both references send 305 and 306 targets.flags 2 with its own GUID. Core sends 0 without the unit. Spell.cpp:4520,4555. Player combat flag delay 50 ms is within tolerance. |
| 70 | 2944 Devouring Plague | Victim 1813 casts 17052 during Devouring Plague. Expected 305 and 306 targets.flags 2 with its own GUID, got 0 and no unit. Spell.cpp:4520,4555. |
| 72 | 10300 Retribution Aura | Retribution Aura expected 169 field_47 to replace 465 with 10300 and field_155 to return to 132. Core retains 465, adds 10300 to field_48 and omits armor removal. Unit.cpp:3218,3355. |
| 80 | 9752 Rip | Cat Form before Rip, SMSG_UPDATE_OBJECT (169) field_166 attack power modifiers expected 120 in both references, got 40. SpellAuras.cpp:5445–5446 and StatSystem.cpp:335. All three streams have six Rip ticks. |
| 81 | 8131 Mana Burn | Victim Bone Armor 16431 during Mana Burn expected 305 and 306 targets.flags 2 with its own GUID, got 0 without unit. Spell.cpp:4520,4555. |
| 83 | 7651 Drain Life | Creature 1813 casts 17052. Both references send 305 and 306 targets.flags 2 with its own GUID. Core sends 0 without the unit. Spell.cpp:4520,4555. Player combat flag delay 50 ms is within tolerance. |
| 95 | 18805 Recombobulate | Recombobulate 18805 expected 305, 304 success, 306 and 336 after equip cooldown. Core sends only 274 at cast. Skill 202 is 300 on both sides. SpellHandler.cpp:139. |

## Agility and armor

Draw 38 (8117) also fails Core's client view consistency check. In both references SMSG_UPDATE_OBJECT (169) increases agility (field_151) from 80 to 93 and armor (field_155) from 167 to 193, then restores both when the effect ends. Core updates agility but sends no armor change. Its fresh projection contains 193 while the client still has 167. [Player::UpdateArmor](https://github.com/vmangos/core/blob/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/game/StatSystem.cpp#L128-L145) adds two armor per point of agility. This is a second symptom for one draw and contributes no extra failure.

### Opening and object seed corrections

Draw 38 retains the incorrect cast item, absent SMSG_CAST_RESULT (304) success and missing armor change. The Warrior fixture lacked form 17 and Battle Stance 2457. Its first free aura slot differed at login. The slot and packed update differences are withdrawn. SMSG_WEATHER (756) is incidental random weather.

Draw 43 retains the incorrect cast item and the target differences. [Spell.cpp lines 4510–4568](https://github.com/vmangos/core/blob/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/game/Spells/Spell.cpp#L4510-L4568) serializes the target and spell results. SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) each expected target mask 2048 and object GUID 17370386461219423156. Core sent mask 0 and omitted the object. The first hit on 306 was that same object in both references and player 2 in Core. The seed lacked the script start for object 160840 and quest 3825 and supplied zero for both template data fields. The pinned importer also emits zeros in those two template fields. The missing script start carries event 3561 and quest 3825. Object activation and opcode 533 differences are withdrawn. The malformed 588 is a decoder observation.

## Crimson Snake setup correction

Draw 29 (10717) remains a mismatch. In both references SMSG_SPELL_GO (306) includes destination coordinates and target flags 64. Core omits the destination and writes 0. The item GUID error also stands. See [the target copy](https://github.com/vmangos/core/blob/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/game/Spells/Spell.cpp#L4555).

The first replay seeded effect 68 but omitted creature template 7567. I withdraw attribution of the missing summon creation, movement, speed and execution messages (169, 221, 766, 588) to Core. The raw comparison still lists those observations to preserve the first replay. They provide no evidence for or against the implementation of the summon itself.
