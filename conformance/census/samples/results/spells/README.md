# First replay of 100 spells
See the [cinematic setup correction](../setup-messages.md). The spell impact review is in progress.

Core `1263a9aefff4a01265a23b80bc06f78b8675cebc` against vMaNGOS `d9173eca3ea08dd985c52dabbcc826898d1d0b77`. See the [frozen rules](../../RULES.md) and [per-draw evidence](evidence.tsv).

See the [per-draw opening audit](opening-audit.tsv) before interpreting [packet differences](differences.tsv). The 29 thin-seed openings have incomplete inputs and draw 2 lacks an opening export. Only independently supported differences decide those rows. [Draw 32](../setup.tsv) is ineligible for the solo fixture and counted under setup.

| Pass | Confirmed Core mismatch | Setup failure | Unrecorded | Other unresolved | Passes with unchecked rates |
| --- | --- | --- | --- | --- | --- |
| 0 | 97 | 2 | 1 | 0 | 0 |

The verified pass fraction is 0/100 (0.0%, 95% Wilson 0.0–3.7%). Identification bounds are [0%, 3%]. The completed-comparison rate is 0/97 (0.0%, 95% Wilson 0.0–3.8%). Completion depends on fixture support and observability, so this rate may be biased. The sample weights entries equally.

| Draw | Entry | Name | Verdict | Evidence or blocker |
| --- | --- | --- | --- | --- |
| 1 | 20914 | Blessing of Sanctuary | mismatch | Seated SMSG_CAST_RESULT (304) result 2 reason 62 expected, got result 0 without a reason. Spell.cpp:5307–5309. |
| 2 | 8004 | Lesser Healing Wave | mismatch | Seated cast started and charged 105 mana instead of refusal 62 |
| 3 | 14290 | Multi-Shot | mismatch | Seated SMSG_CAST_RESULT (304) result 2 reason 62 expected, got result 0 without a reason. Spell.cpp:5307–5309. |
| 4 | 4987 | Cleanse | mismatch | Seated SMSG_CAST_RESULT (304) result 2 reason 62 expected, got result 0 without a reason. Spell.cpp:5307–5309. |
| 5 | 24696 | Summon Murky | mismatch | SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) cast_item expected item 4611686018427387926 (Core item 4611686018427387914), got caster 2. Spell.cpp:4511,4545. |
| 6 | 15632 | Distracting Shot | mismatch | Seated SMSG_CAST_RESULT (304) result 2 reason 62 expected, got result 0 without a reason. Spell.cpp:5307–5309. |
| 7 | 25974 | Deadly Poison | mismatch | SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) cast_item expected item 4611686018427387954 (Core item 4611686018427387915), got caster 2. Spell.cpp:4511,4545. |
| 8 | 18234 | Food | mismatch | SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) cast_item expected item 4611686018427387942 (Core item 4611686018427387914), got caster 2. Spell.cpp:4511,4545. |
| 9 | 2555 | Recipe: Cooked Crab Claw | mismatch | SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) cast_item expected item 4611686018427387978 (Core item 4611686018427387914), got caster 2. Spell.cpp:4511,4545. |
| 10 | 19882 | Track Giants | mismatch | SMSG_UPDATE_OBJECT (169) field_1104 expected 1 then 16, absent both times. Aura 19882 should replace 1494 in field_47, Core adds field_48. SpellAuras.cpp:2918–2920. |
| 11 | 18397 | Filling | mismatch | SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) cast_item expected item 4611686018427387958 (Core item 4611686018427387914), got caster 2. Spell.cpp:4511,4545. Product 14339 in 358 expected slot 26 before input destruction, got slot 25 after destruction. SpellEffects.cpp:1965 and Spell.cpp:3878. |
| 12 | 691 | Summon Felhunter | mismatch | Seated 691 expected SMSG_CAST_RESULT (304) result 2 reason 62. Core begins 305 and only reports interruption (35) in the next step, then succeeds. Spell.cpp:5307–5309. |
| 13 | 16695 | Plans: Runic Plate Shoulders | mismatch | SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) cast_item expected item 4611686018427387956 (Core item 4611686018427387914), got caster 2. Spell.cpp:4511,4545. |
| 14 | 24413 | First Aid | setup | First Aid 24413 requires Arathi Basin area 3358 (spell_area). The isolated map 1 setup returned 304 reason 93 despite the injury and skill. No battleground instance was available. |
| 15 | 14283 | Arcane Shot | mismatch | Seated SMSG_CAST_RESULT (304) result 2 reason 62 expected, got result 0 without a reason. Spell.cpp:5307–5309. |
| 16 | 3947 | Crafted Solid Shot | mismatch | SMSG_SPELL_START (305) duration expected 3000 ms at skill 300, got 5125 ms. SpellEntry.cpp:483–485. Reagent destroys (170) precede result (304), Core sends them after go (306). Spell.cpp:3717–3720. |
| 17 | 15866 | Recipe: Mystery Stew | mismatch | SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) cast_item expected item 4611686018427387939 (Core item 4611686018427387914), got caster 2. Spell.cpp:4511,4545. |
| 18 | 9970 | Heavy Mithril Helm | mismatch | SMSG_SPELL_START (305) duration expected 30000 ms at skill 300, got 60000 ms. SpellEntry.cpp:483–485. Reagent destroys (170) precede result (304), Core sends them after go (306). Spell.cpp:3717–3720. |
| 19 | 2553 | Recipe: Goretusk Liver Pie | mismatch | SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) cast_item expected item 4611686018427387977 (Core item 4611686018427387914), got caster 2. Spell.cpp:4511,4545. |
| 20 | 15294 | Dark Iron Sunderer | mismatch | SMSG_SPELL_START (305) duration expected 15000 ms at skill 300, got 45000 ms. SpellEntry.cpp:483–485. Reagent destroys (170) precede result (304), Core sends them after go (306). Spell.cpp:3717–3720. |
| 21 | 24352 | Devilsaur Fury | mismatch | Opening 169 expected quiver 2101 in bag slot 19, got backpack 24. Ammo 2512 occupies 25. Slot 26 expected 19991, got 117. 19991 is in 28. Equip fails and spell 24352 never starts. Player.cpp:540–575. |
| 22 | 17432 | Opening Stratholme Postbox | mismatch | SMSG_CAST_RESULT (304) result expected 0 on postbox 176346 with key 13302, Core returned 2 reason 10. Both references hit the object and executed effect 59. Spell.cpp:3720 and SpellEffects.cpp:2100–2116. |
| 23 | 23469 | Minor Healthstone | mismatch | SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) cast_item expected item 4611686018427387933 (Core item 4611686018427387914), got caster 2. Spell.cpp:4511,4545. |
| 24 | 25997 | Eye for an Eye | unrecorded | Eye for an Eye 25997 requires an incoming spell critical and retaliation. No verified pair established that branch. The protocol forbids selecting a favorable roll. |
| 25 | 19740 | Blessing of Might | mismatch | Seated SMSG_CAST_RESULT (304) result 2 reason 62 expected, got result 0 without a reason. Spell.cpp:5307–5309. |
| 26 | 2667 | Runed Copper Breastplate | mismatch | SMSG_SPELL_START (305) duration expected 5000 ms at skill 300, got 12500 ms. SpellEntry.cpp:483–485. Reagent destroys (170) precede result (304), Core sends them after go (306). Spell.cpp:3717–3720. |
| 27 | 18422 | Cloak of Fire | mismatch | SMSG_SPELL_START (305) duration expected 30000 ms at skill 300, got 60000 ms. SpellEntry.cpp:483–485. Reagent destroys (170) precede result (304), Core sends them after go (306). Spell.cpp:3717–3720. |
| 28 | 18560 | Mooncloth | mismatch | SMSG_SPELL_START (305) duration expected 30000 ms at skill 300, got 60000 ms. SpellEntry.cpp:483–485. Reagent destroys (170) precede result (304), Core sends them after go (306). Spell.cpp:3717–3720. |
| 29 | 10717 | Summon Crimson Snake | mismatch | SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) cast_item expected item 4611686018427387987 (Core item 4611686018427387914), got caster 2. Spell.cpp:4511,4545. |
| 30 | 6390 | Stoneclaw Totem | mismatch | SMSG_SPELL_GO (306) targets.flags expected 64 with destination, got 0 without destination. Spell.cpp:4555. Both cooldown refusals agree. |
| 31 | 6364 | Searing Totem | mismatch | SMSG_SPELL_GO (306) targets.flags expected 64 with destination, got 0 without destination. Spell.cpp:4555. Both cooldown refusals agree. |
| 32 | 24733 | Bat Costume | setup | Both Bat Costume casts had empty SMSG_SPELL_GO hit and miss lists. The required party member was absent in this solo fixture, so no positive effect was comparable. |
| 33 | 10013 | Ebon Shiv | mismatch | SMSG_SPELL_START (305) duration expected 30000 ms at skill 300, got 60000 ms. SpellEntry.cpp:483–485. Reagent destroys (170) precede result (304), Core sends them after go (306). Spell.cpp:3717–3720. |
| 34 | 15296 | Dark Iron Plate | mismatch | SMSG_SPELL_START (305) duration expected 15000 ms at skill 300, got 45000 ms. SpellEntry.cpp:483–485. Reagent destroys (170) precede result (304), Core sends them after go (306). Spell.cpp:3717–3720. |
| 35 | 19699 | Tame Nightsaber Stalker | mismatch | Opening 169 expected quiver 2101 in bag slot 19, got backpack 24. Ammo 2512 occupies 25. Slot 26 expected 15922, got 117. 15922 is in 28. The request casts food spell 433 instead of 19699. Player.cpp:540–575. |
| 36 | 18441 | Ghostweave Pants | mismatch | SMSG_SPELL_START (305) duration expected 30000 ms at skill 300, got 60000 ms. SpellEntry.cpp:483–485. Reagent destroys (170) precede result (304), Core sends them after go (306). Spell.cpp:3717–3720. |
| 37 | 19669 | Arcanite Skeleton Key | mismatch | SMSG_SPELL_START (305) duration expected 4000 ms at skill 300, got 8000 ms. SpellEntry.cpp:483–485. Reagent destroys (170) precede result (304), Core sends them after go (306). Spell.cpp:3717–3720. |
| 38 | 8117 | Agility | mismatch | SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) cast_item expected item 4611686018427387919 (Core item 4611686018427387914), got caster 2. Spell.cpp:4511,4545. |
| 39 | 2394 | Blue Linen Shirt | mismatch | SMSG_SPELL_START (305) duration expected 3000 ms at skill 300, got 5125 ms. SpellEntry.cpp:483–485. Reagent destroys (170) precede result (304), Core sends them after go (306). Spell.cpp:3717–3720. |
| 40 | 3383 | Recipe: Barbecued Buzzard Wing | mismatch | SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) cast_item expected item 4611686018427387941 (Core item 4611686018427387914), got caster 2. Spell.cpp:4511,4545. |
| 41 | 15975 | Plans: Searing Golden Blade | mismatch | SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) cast_item expected item 4611686018427387957 (Core item 4611686018427387914), got caster 2. Spell.cpp:4511,4545. |
| 42 | 10630 | Gauntlets of the Sea | mismatch | SMSG_SPELL_START (305) duration expected 30000 ms at skill 300, got 60000 ms. SpellEntry.cpp:483–485. Reagent destroys (170) precede result (304), Core sends them after go (306). Spell.cpp:3717–3720. |
| 43 | 13484 | Plant Gor'tesh Head | mismatch | SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) cast_item expected item 4611686018427387999 (Core item 4611686018427387914), got caster 2. Spell.cpp:4511,4545. |
| 44 | 6805 | Dousing | mismatch | Dousing 6805 expected start 305 on object 20807 and 304 result 0, got no start and 304 result 2 reason 10. Lock 98 needs item 5868. Spell.cpp:5968–6045. |
| 45 | 20282 | Judgement of Righteousness | mismatch | Judgement 20271 without a seal expected 304 result 2 reason 18, got 0. With the seal, Core returns 60 on cooldown. Spell.cpp:5392–5393. |
| 46 | 23679 | Elementals Deck | mismatch | SMSG_SPELL_START (305) cast_item expected item 4611686018427387926 (Core item 4611686018427387914), got caster 2. Go (306) correctly identifies the caster after reagent consumption. Spell.cpp:4511,4545. |
| 47 | 24245 | String Together Heads | mismatch | SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) cast_item expected item 4611686018427387958 (Core item 4611686018427387914), got caster 2. Spell.cpp:4511,4545. |
| 48 | 5246 | Intimidating Shout | mismatch | Use 5633 expected 306 spell 6613 before Intimidating Shout, got 274 without go. Then 5246 returns 304 reason 77 instead of success. SpellHandler.cpp:139. |
| 49 | 20427 | Devour Magic | mismatch | SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) cast_item expected item 4611686018427387987 (Core item 4611686018427387915), got caster 2. Spell.cpp:4511,4545. |
| 50 | 3761 | Fine Leather Tunic | mismatch | SMSG_SPELL_START (305) duration expected 5000 ms at skill 300, got 12500 ms. SpellEntry.cpp:483–485. Reagent destroys (170) precede result (304), Core sends them after go (306). Spell.cpp:3717–3720. |
| 51 | 6780 | Wrath | mismatch | Wrath 6780 launch expected 169 player field_46 to gain 524288 within 100 ms of 306 (5 and 4 ms), got it after 450 ms. Spell.cpp:3782 and Unit.cpp:5929. |
| 52 | 3977 | Crude Scope | mismatch | SMSG_SPELL_START (305) duration expected 4000 ms at skill 300, got 8000 ms. SpellEntry.cpp:483–485. Reagent destroys (170) precede result (304), Core sends them after go (306). Spell.cpp:3717–3720. |
| 53 | 18439 | Brightcloth Pants | mismatch | SMSG_SPELL_START (305) duration expected 30000 ms at skill 300, got 60000 ms. SpellEntry.cpp:483–485. Reagent destroys (170) precede result (304), Core sends them after go (306). Spell.cpp:3717–3720. |
| 54 | 19878 | Track Demons | mismatch | SMSG_UPDATE_OBJECT (169) field_1104 expected 1 then 4, absent both times. SpellAuras.cpp:2918–2920. |
| 55 | 26439 | Schematic: Large Green Rocket Cluster | mismatch | SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) cast_item expected item 4611686018427387999 (Core item 4611686018427387914), got caster 2. Spell.cpp:4511,4545. |
| 56 | 19157 | Pattern: Green Dragonscale Breastplate | mismatch | SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) cast_item expected item 4611686018427387973 (Core item 4611686018427387914), got caster 2. Spell.cpp:4511,4545. |
| 57 | 19187 | Pattern: Wicked Leather Headband | mismatch | SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) cast_item expected item 4611686018427387919 (Core item 4611686018427387914), got caster 2. Spell.cpp:4511,4545. |
| 58 | 20069 | Formula: Enchant Shield - Greater Stamina | mismatch | SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) cast_item expected item 4611686018427387935 (Core item 4611686018427387914), got caster 2. Spell.cpp:4511,4545. |
| 59 | 8972 | Maul | mismatch | Maul 8972 expected SMSG_SPELL_START (305) once before the queued swing, got none. Both sides send 306 at the swing. Spell.cpp:3490,4492. |
| 60 | 18452 | Mooncloth Circlet | mismatch | SMSG_SPELL_START (305) duration expected 30000 ms at skill 300, got 60000 ms. SpellEntry.cpp:483–485. Reagent destroys (170) precede result (304), Core sends them after go (306). Spell.cpp:3717–3720. |
| 61 | 21944 | Pattern: Gloves of the Greatfather | mismatch | SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) cast_item expected item 4611686018427387983 (Core item 4611686018427387914), got caster 2. Spell.cpp:4511,4545. |
| 62 | 18563 | Ritual: Mooncloth | mismatch | SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) cast_item expected item 4611686018427387999 (Core item 4611686018427387914), got caster 2. Spell.cpp:4511,4545. |
| 63 | 23248 | Great Gray Kodo | mismatch | SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) cast_item expected item 4611686018427387917 (Core item 4611686018427387912), got caster 2. Spell.cpp:4511,4545. |
| 64 | 9472 | Flash Heal | mismatch | Seated Flash Heal expected 304 result 2 reason 62. Core starts 305 and completes 306 during stand with no refusal. Spell.cpp:5307–5309. |
| 65 | 2169 | Dark Leather Tunic | mismatch | SMSG_SPELL_START (305) duration expected 5000 ms at skill 300, got 12500 ms. SpellEntry.cpp:483–485. Reagent destroys (170) precede result (304), Core sends them after go (306). Spell.cpp:3717–3720. |
| 66 | 18809 | Pyroblast | mismatch | Pyroblast 18809 expected 169 player field_46 combat bit within 100 ms of 306 (3 ms twice), got it after 300 ms. Spell.cpp:3782 and Unit.cpp:5929. |
| 67 | 15255 | Mechanical Repair Kit | mismatch | SMSG_SPELL_START (305) duration expected 4000 ms at skill 300, got 8000 ms. SpellEntry.cpp:483–485. Reagent destroys (170) precede result (304), Core sends them after go (306). Spell.cpp:3717–3720. |
| 68 | 9785 | Blacksmithing | mismatch | Seated SMSG_CAST_RESULT (304) result 2 reason 62 expected, got result 0 without a reason. Spell.cpp:5307–5309. |
| 69 | 26407 | Festive Red Pant Suit | mismatch | SMSG_SPELL_START (305) duration expected 15000 ms at skill 300, got 45000 ms. SpellEntry.cpp:483–485. Reagent destroys (170) precede result (304), Core sends them after go (306). Spell.cpp:3717–3720. |
| 70 | 2944 | Devouring Plague | mismatch | Victim 1813 casts 17052 during Devouring Plague. Expected 305 and 306 targets.flags 2 with its own GUID, got 0 and no unit. Spell.cpp:4520,4555. |
| 71 | 11349 | Armor | mismatch | SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) cast_item expected item 4611686018427387919 (Core item 4611686018427387914), got caster 2. Spell.cpp:4511,4545. |
| 72 | 10300 | Retribution Aura | mismatch | Retribution Aura expected 169 field_47 to replace 465 with 10300 and field_155 to return to 132. Core retains 465, adds 10300 to field_48 and omits armor removal. Unit.cpp:3218,3355. |
| 73 | 26427 | Large Green Rocket Cluster | mismatch | SMSG_SPELL_START (305) duration expected 3000 ms at skill 300, got 5125 ms. SpellEntry.cpp:483–485. Reagent destroys (170) precede result (304), Core sends them after go (306). Spell.cpp:3717–3720. |
| 74 | 9933 | Heavy Mithril Pants | mismatch | SMSG_SPELL_START (305) duration expected 30000 ms at skill 300, got 60000 ms. SpellEntry.cpp:483–485. Reagent destroys (170) precede result (304), Core sends them after go (306). Spell.cpp:3717–3720. |
| 75 | 21149 | Egg Nog | mismatch | SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) cast_item expected item 4611686018427387931 (Core item 4611686018427387914), got caster 2. Spell.cpp:4511,4545. |
| 76 | 6129 | Conjure Food | mismatch | Seated Conjure Food expected 304 result 2 reason 62, got a start (305) then an interruption (304 reason 35) at the standing cast. Spell.cpp:5307–5309. |
| 77 | 20269 | Enchanted Gaea Seed | mismatch | SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) cast_item expected item 4611686018427387937 (Core item 4611686018427387914), got caster 2. Spell.cpp:4511,4545. |
| 78 | 1244 | Power Word: Fortitude | mismatch | Seated SMSG_CAST_RESULT (304) result 2 reason 62 expected, got result 0 without a reason. Spell.cpp:5307–5309. |
| 79 | 10201 | Arcane Explosion | mismatch | Seated SMSG_CAST_RESULT (304) result 2 reason 62 expected, got result 0 without a reason. Spell.cpp:5307–5309. |
| 80 | 9752 | Rip | mismatch | Cat Form before Rip, SMSG_UPDATE_OBJECT (169) field_166 attack power modifiers expected 120 in both references, got 40. SpellAuras.cpp:5445–5446 and StatSystem.cpp:335. All three streams have six Rip ticks. |
| 81 | 8131 | Mana Burn | mismatch | Victim Bone Armor 16431 during Mana Burn expected 305 and 306 targets.flags 2 with its own GUID, got 0 without unit. Spell.cpp:4520,4555. |
| 82 | 26677 | Cure Poison | mismatch | SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) cast_item expected item 4611686018427387963 (Core item 4611686018427387914), got caster 2. Spell.cpp:4511,4545. |
| 83 | 7651 | Drain Life | mismatch | Drain Life expected 169 player field_46 combat bit within 100 ms of 306 (5 and 4 ms), got it after 450 ms. Spell.cpp:1678 and Unit.cpp:5929. |
| 84 | 26265 | Create Elune Stone | mismatch | SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) cast_item expected item 4611686018427387927 (Core item 4611686018427387914), got caster 2. Spell.cpp:4511,4545. |
| 85 | 1123 | Ritual of Doom | mismatch | SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) cast_item expected item 4611686018427387948 (Core item 4611686018427387915), got caster 2. Spell.cpp:4511,4545. |
| 86 | 13554 | Serpent Sting | mismatch | Serpent Sting 13554 expected 305 duration 0 and immediate 306, got 500 ms for both. SpellCastTimes row 18 is −1000000 before the ranged addition and final clamp. SpellEntry.cpp:483–484,511–514. |
| 87 | 23712 | Pattern: Dawn Treaders | mismatch | SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) cast_item expected item 4611686018427387985 (Core item 4611686018427387914), got caster 2. Spell.cpp:4511,4545. |
| 88 | 10005 | Dazzling Mithril Rapier | mismatch | SMSG_SPELL_START (305) duration expected 30000 ms at skill 300, got 60000 ms. SpellEntry.cpp:483–485. Reagent destroys (170) precede result (304), Core sends them after go (306). Spell.cpp:3717–3720. |
| 89 | 3502 | Green Iron Helm | mismatch | SMSG_SPELL_START (305) duration expected 10000 ms at skill 300, got 25000 ms. SpellEntry.cpp:483–485. Reagent destroys (170) precede result (304), Core sends them after go (306). Spell.cpp:3717–3720. |
| 90 | 12083 | Stormcloth Headband | mismatch | SMSG_SPELL_START (305) duration expected 30000 ms at skill 300, got 60000 ms. SpellEntry.cpp:483–485. Reagent destroys (170) precede result (304), Core sends them after go (306). Spell.cpp:3717–3720. |
| 91 | 9972 | Ornate Mithril Breastplate | mismatch | SMSG_SPELL_START (305) duration expected 30000 ms at skill 300, got 60000 ms. SpellEntry.cpp:483–485. Reagent destroys (170) precede result (304), Core sends them after go (306). Spell.cpp:3717–3720. |
| 92 | 8334 | Practice Lock | mismatch | SMSG_SPELL_START (305) duration expected 4000 ms at skill 300, got 8000 ms. SpellEntry.cpp:483–485. Reagent destroys (170) precede result (304), Core sends them after go (306). Spell.cpp:3717–3720. |
| 93 | 14752 | Divine Spirit | mismatch | Seated SMSG_CAST_RESULT (304) result 2 reason 62 expected, got result 0 without a reason. Spell.cpp:5307–5309. |
| 94 | 20431 | Tainted Blood | mismatch | SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) cast_item expected item 4611686018427388016 (Core item 4611686018427387915), got caster 2. Spell.cpp:4511,4545. |
| 95 | 18805 | Recombobulate | mismatch | Recombobulate 18805 expected 305, 304 success, 306 and 336 after equip cooldown. Core sends only 274 at cast. Skill 202 is 300 on both sides. SpellHandler.cpp:139. |
| 96 | 23246 | Purple Skeletal Warhorse | mismatch | SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) cast_item expected item 4611686018427387919 (Core item 4611686018427387914), got caster 2. Spell.cpp:4511,4545. |
| 97 | 18497 | Pattern: Runecloth Boots | mismatch | SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) cast_item expected item 4611686018427387935 (Core item 4611686018427387914), got caster 2. Spell.cpp:4511,4545. |
| 98 | 7931 | Heavy Silk Bandage | mismatch | SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) cast_item expected item 4611686018427387951 (Core item 4611686018427387914), got caster 2. Spell.cpp:4511,4545. |
| 99 | 20709 | Arcanite Skeleton Key | mismatch | SMSG_SPELL_START (305) and SMSG_SPELL_GO (306) cast_item expected key 4611686018427387919 (Core item 4611686018427387914), got caster 2. Item target mask 16 becomes 0. Both references open the target box (352). Spell.cpp:4511,4545,4555. |
| 100 | 10600 | Nature Resistance Totem | mismatch | Seated SMSG_CAST_RESULT (304) result 2 reason 62 expected, got result 0 without a reason. Spell.cpp:5307–5309. |
