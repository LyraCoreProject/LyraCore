# Event-credit quest audit

This review compared the World Source SQLite database, quest statements, EventAI reducers
and Compatibility Manifest with the pinned C++ source. The inputs stayed local.

Source pin: `464179081673cfd240f7ffe7f0daf96bca0b5a70`, patch 10, client build 5875. The production quest plan determines scope; area-trigger objectives are excluded from this event-credit rule. This is a static source and import audit, not a gameplay test of every quest.

Of 176 selected quests marked for event credit, 34 with emitted credit and 1 without a working grant retain an event requirement. Of the 34, 12 are the Taming the Beast quests, 17 are credited by a quest complete spell an item's use casts and 4 by Arathi Basin. The other 141 complete through their normal imported objectives. This is an eligibility audit; it does not establish the missing scripted scenes.

| Fallback source category | Quests |
| --- | ---: |
| Refused SQL | 11 |
| Script without dispatcher | 61 |
| C++ spell effect | 39 |
| C++ script | 60 |
| No grant source located | 3 |

Categories are exclusive in the table above, taking SQL before C++ when both exist. References below retain all sources found. A quest constant locates its script but does not by itself prove a reachable credit call.

The twelve Taming the Beast quests are 6061–6064, 6082–6085, 6087–6088 and 6101–6102. Quest 6086 is Training the Beast, which has no objectives. Their source credit spells are cast by the taming aura callback in `SpellAuras.cpp` `Aura::HandleAuraDummy` when the rod's channel ends. The importer now writes each rod's dummy Aura as one periodic trigger of its credit spell at the channel's end (`spell_overrides::TAMING_ROD_CASTS`), imports effect 16 as `E_QUEST_COMPLETE`, and gates these twelve quests on that event; the table below records them so. Reward spell 5300 of Training the Beast teaches its three spells through the existing reward path. An earlier Native check found that casting the rod deleted the required item on Core 928e3489; the rods carry 3 positive charges, which the current Module spends without deleting the item. The rod's required target and its 10-minute Despawn Caster remain Feature Ledger gaps in `conformance/features/quests/quest_progress.toml`.

Seventeen more quests of the C++ spell effect category are credited by a quest complete spell that an item's first on-use slot casts, and the importer gates them on that event: 28, 29, 754, 758, 760, 924, 1086, 2520, 2932, 4734, 4771, 5088, 5096, 7843, 8240, 8373 and 9051. A spell's RequiresSpellFocus is checked before its quest complete effect runs. The Module's Arathi Basin code credits 8114, 8115, 8121 and 8122, which are gated too. Druid of the Claw 2561 stays ungated: its Voodoo Charm must be used on Rageclaw's corpse, a hostile unit, and the Module refuses Release Rageclaw 10617's ally-target dummy there. The 5 left, 7141, 7142, 8149, 8150 and 8868, are cast by vmangos code or scripts LyraCore does not run and stay ungated.

Quest 2460 requires Shenthul's salute event 340101. Condition 806 tests the active incomplete quest, and command 7 grants credit within 20 yards, including both units' bounding radii. Quest 2608 retains its classic event gate and cannot complete on accept. Condition 3694 and speech overrides translate, but generic script 2608 remains refused. Its persistent emote state 69, clearing state 0, source-relative move at 4 seconds and point-movement controller options at 14, 20 and 30 seconds are missing. Command 7 at 33 seconds is therefore not emitted. This is a known completion regression against classic, held rather than granting free credit.

The prior ledger had 15 quests refused at command 7, rather than 14: 219, 452, 590, 648, 836, 1173, 2767, 3367, 3382, 3982, 4265, 4901, 5713, 5944 and 6523. Distance/group fields now translate for all 15. Nine scripts have no translated event dispatcher. The remaining scripts still refuse command 34 for 648, 836 and 2767, command flags for 3382, command 20 for 5713, and command 71 for 5944. Quest 4265 has a separate start script without a classic dispatcher. Thus none of those quests gains a complete emitted grant sequence from this command fix alone. Shenthul 2460 is the new working credit source.

| Quest | Outcome | Source category | Source reference and reason |
| ---: | --- | --- | --- |
| 28 | Event requirement; item use credit spell | C++ spell effect | `spell_template:19719`, effect 2: quest-complete effect 16; `SpellEffects.cpp:EffectQuestComplete` |
| 29 | Event requirement; item use credit spell | C++ spell effect | `spell_template:19719`, effect 3: quest-complete effect 16; `SpellEffects.cpp:EffectQuestComplete` |
| 219 | Normal objectives; no event gate | Script without dispatcher | `generic_scripts:21901`: `no-translated-event-starts-script` |
| 273 | Normal objectives; no event gate | C++ script | `src/scripts/eastern_kingdoms/loch_modan/loch_modan.cpp:128` (quest constant or credit call) |
| 309 | Normal objectives; no event gate | C++ script | `src/scripts/eastern_kingdoms/loch_modan/loch_modan.cpp:36` (quest constant or credit call) |
| 434 | Normal objectives; no event gate | Script without dispatcher | `creature_movement_scripts:175407`: `no-classic-import-dispatcher` |
| 435 | Normal objectives; no event gate | C++ script | `src/scripts/eastern_kingdoms/silverpine_forest/silverpine_forest.cpp:62` (quest constant or credit call) |
| 452 | Normal objectives; no event gate | Script without dispatcher | `generic_scripts:45204`: `no-translated-event-starts-script` |
| 590 | Normal objectives; no event gate | Script without dispatcher | `generic_scripts:591`: `no-translated-event-starts-script` |
| 648 | Normal objectives; no event gate | Refused SQL | `generic_scripts:64802`: `script:64802:command:34:parameters` |
| 660 | Normal objectives; no event gate | C++ script | `src/scripts/eastern_kingdoms/arathi_highlands/arathi_highlands.cpp:339` (quest constant or credit call) |
| 665 | Normal objectives; no event gate | C++ script | `src/scripts/eastern_kingdoms/arathi_highlands/arathi_highlands.cpp:47` (quest constant or credit call) |
| 667 | Normal objectives; no event gate | C++ script | `src/scripts/eastern_kingdoms/arathi_highlands/arathi_highlands.cpp:135` (quest constant or credit call) |
| 731 | Normal objectives; no event gate | C++ script | `src/scripts/kalimdor/darkshore/darkshore.cpp:223` (quest constant or credit call) |
| 754 | Event requirement; item use credit spell | C++ spell effect | `spell_template:4975`, effect 2: quest-complete effect 16; `SpellEffects.cpp:EffectQuestComplete` |
| 758 | Event requirement; item use credit spell | C++ spell effect | `spell_template:4977`, effect 2: quest-complete effect 16; `SpellEffects.cpp:EffectQuestComplete` |
| 760 | Event requirement; item use credit spell | C++ spell effect | `spell_template:4978`, effect 2: quest-complete effect 16; `SpellEffects.cpp:EffectQuestComplete` |
| 836 | Normal objectives; no event gate | Refused SQL | `generic_scripts:83602`: `script:83602:command:34:parameters` |
| 863 | Normal objectives; no event gate | C++ script | `src/scripts/kalimdor/the_barrens/the_barrens.cpp:449` (quest constant or credit call) |
| 898 | Normal objectives; no event gate | C++ script | `src/scripts/kalimdor/the_barrens/the_barrens.cpp:91` (quest constant or credit call) |
| 910 | Normal objectives; no event gate | C++ script | `src/scripts/world/areatrigger_scripts.cpp:40`, orphan trigger table and `AreaExploredOrEventHappens` at line 51 |
| 911 | Normal objectives; no event gate | C++ script | `src/scripts/world/areatrigger_scripts.cpp:39`, orphan trigger table and `AreaExploredOrEventHappens` at line 51 |
| 924 | Event requirement; item use credit spell | C++ spell effect | `spell_template:5099`, effect 2: quest-complete effect 16; `SpellEffects.cpp:EffectQuestComplete` |
| 938 | Normal objectives; no event gate | Refused SQL | `generic_scripts:93801`: `script:93801:command-flags-or-swap` |
| 945 | Normal objectives; no event gate | C++ script | `src/scripts/kalimdor/darkshore/darkshore.cpp:434` (quest constant or credit call) |
| 975 | Normal objectives; no event gate | Script without dispatcher | `quest_start_scripts:975`: `no-classic-import-dispatcher` |
| 976 | Normal objectives; no event gate | C++ script | `src/scripts/kalimdor/ashenvale/ashenvale.cpp:268` (quest constant or credit call) |
| 994 | Normal objectives; no event gate | C++ script | `src/scripts/kalimdor/darkshore/darkshore.cpp:515` (quest constant or credit call) |
| 995 | Normal objectives; no event gate | C++ script | `src/scripts/kalimdor/darkshore/darkshore.cpp:516` (quest constant or credit call) |
| 1086 | Event requirement; item use credit spell | C++ spell effect | `spell_template:6620`, effect 2: quest-complete effect 16; `SpellEffects.cpp:EffectQuestComplete` |
| 1090 | Normal objectives; no event gate | C++ script | `src/scripts/kalimdor/stonetalon_mountains/stonetalon_mountains.cpp:30` (quest constant or credit call) |
| 1144 | Normal objectives; no event gate | C++ script | `src/scripts/kalimdor/the_barrens/razorfen_kraul/razorfen_kraul.cpp:36` (quest constant or credit call) |
| 1173 | Normal objectives; no event gate | Script without dispatcher | `generic_scripts:117301`: `no-translated-event-starts-script` |
| 1222 | Normal objectives; no event gate | C++ script | `src/scripts/kalimdor/dustwallow_marsh/dustwallow_marsh.cpp:448` (quest constant or credit call) |
| 1249 | Normal objectives; no event gate | C++ script | `src/scripts/eastern_kingdoms/wetlands/wetlands.cpp:45` (quest constant or credit call) |
| 1265 | Normal objectives; no event gate | C++ script | `src/scripts/kalimdor/dustwallow_marsh/dustwallow_marsh.cpp:39` (quest constant or credit call) |
| 1270 | Normal objectives; no event gate | C++ script | `src/scripts/kalimdor/dustwallow_marsh/dustwallow_marsh.cpp:449` (quest constant or credit call) |
| 1273 | Normal objectives; no event gate | Refused SQL | `generic_scripts:12731`: `script:12731:command-flags-or-swap` |
| 1324 | Normal objectives; no event gate | Refused SQL | `generic_scripts:132401`: `script:132401:command:22:parameters`; `src/scripts/kalimdor/dustwallow_marsh/dustwallow_marsh.cpp:40` (quest constant or credit call) |
| 1393 | Normal objectives; no event gate | C++ script | `src/scripts/eastern_kingdoms/swamp_of_sorrows/swamp_of_sorrows.cpp:36` (quest constant or credit call) |
| 1440 | Normal objectives; no event gate | C++ script | `src/scripts/kalimdor/desolace/desolace.cpp:249` (quest constant or credit call) |
| 1447 | Normal objectives; no event gate | C++ script | `src/scripts/eastern_kingdoms/stormwind_city/stormwind_city.cpp:118` (quest constant or credit call) |
| 1479 | Normal objectives; no event gate | C++ script | `src/scripts/world/areatrigger_scripts.cpp:36`, orphan trigger table and `AreaExploredOrEventHappens` at line 51 |
| 1558 | Normal objectives; no event gate | C++ script | `src/scripts/world/areatrigger_scripts.cpp:38`, orphan trigger table and `AreaExploredOrEventHappens` at line 51 |
| 1560 | Normal objectives; no event gate | C++ script | `src/scripts/kalimdor/tanaris/tanaris.cpp:48` (quest constant or credit call) |
| 1640 | Normal objectives; no event gate | C++ script | `src/scripts/eastern_kingdoms/stormwind_city/stormwind_city.cpp:39` (quest constant or credit call) |
| 1651 | Normal objectives; no event gate | C++ script | `src/scripts/eastern_kingdoms/westfall/westfall.cpp:44` (quest constant or credit call) |
| 1687 | Normal objectives; no event gate | C++ script | `src/scripts/world/areatrigger_scripts.cpp:41`, orphan trigger table and `AreaExploredOrEventHappens` at line 51 |
| 1800 | Normal objectives; no event gate | C++ script | `src/scripts/world/areatrigger_scripts.cpp:37`, orphan trigger table and `AreaExploredOrEventHappens` at line 51 |
| 1950 | Normal objectives; no event gate | C++ script | `src/scripts/kalimdor/thousand_needles/thousand_needles.cpp:224` (quest constant or credit call) |
| 2278 | Normal objectives; no event gate | Script without dispatcher | `gossip_scripts:576`: `no-classic-import-dispatcher` |
| 2460 | Event requirement; emitted credit | Refused SQL | `creature_ai_scripts:340101`, event `340101`: `emitted credit` |
| 2480 | Normal objectives; no event gate | Script without dispatcher | `quest_start_scripts:2480`: `no-classic-import-dispatcher` |
| 2520 | Event requirement; item use credit spell | C++ spell effect | `spell_template:10459`, effect 2: quest-complete effect 16; `SpellEffects.cpp:EffectQuestComplete` |
| 2561 | Normal objectives; no event gate | C++ spell effect | `spell_template:10617`, effect 2: quest-complete effect 16; `SpellEffects.cpp:EffectQuestComplete`; `spell_template:14804`, effect 1: quest-complete effect 16; `SpellEffects.cpp:EffectQuestComplete` |
| 2608 | Event requirement; grant unsupported | Refused SQL | `generic_scripts:2608`: `script:2608:command:1:parameters` |
| 2742 | Normal objectives; no event gate | C++ script | `src/scripts/eastern_kingdoms/hinterlands/hinterlands.cpp:45` (quest constant or credit call) |
| 2744 | Normal objectives; no event gate | Script without dispatcher | `gossip_scripts:2744`: `no-classic-import-dispatcher` |
| 2755 | Normal objectives; no event gate | Script without dispatcher | `quest_start_scripts:2755`: `no-classic-import-dispatcher` |
| 2765 | Normal objectives; no event gate | Script without dispatcher | `quest_start_scripts:2765`: `no-classic-import-dispatcher` |
| 2767 | Normal objectives; no event gate | Refused SQL | `generic_scripts:276702`: `script:276702:command:34:parameters` |
| 2784 | Normal objectives; no event gate | Script without dispatcher | `gossip_scripts:842`: `no-classic-import-dispatcher` |
| 2801 | Normal objectives; no event gate | Script without dispatcher | `gossip_scripts:881`: `no-classic-import-dispatcher` |
| 2843 | Normal objectives; no event gate | Script without dispatcher | `quest_start_scripts:2843`: `no-classic-import-dispatcher` |
| 2845 | Normal objectives; no event gate | C++ script | `src/scripts/kalimdor/feralas/feralas.cpp:58` (quest constant or credit call) |
| 2904 | Normal objectives; no event gate | C++ script | `src/scripts/eastern_kingdoms/dun_morogh/gnomeregan/gnomeregan.cpp:654` (quest constant or credit call) |
| 2932 | Event requirement; item use credit spell | C++ spell effect | `spell_template:11547`, effect 2: quest-complete effect 16; `SpellEffects.cpp:EffectQuestComplete` |
| 2936 | Normal objectives; no event gate | C++ script | `src/scripts/kalimdor/tanaris/zulfarrak/zulfarrak.cpp:516` (quest constant or credit call); `src/scripts/kalimdor/tanaris/zulfarrak/zulfarrak.cpp:517` (quest constant or credit call) |
| 2954 | Normal objectives; no event gate | Script without dispatcher | `gossip_scripts:1066`: `no-classic-import-dispatcher` |
| 2969 | Normal objectives; no event gate | C++ script | `src/scripts/kalimdor/feralas/feralas.cpp:591` (quest constant or credit call) |
| 2992 | Normal objectives; no event gate | Script without dispatcher | `quest_start_scripts:2992`: `no-classic-import-dispatcher` |
| 3141 | Normal objectives; no event gate | Script without dispatcher | `gossip_scripts:3142`: `no-classic-import-dispatcher` |
| 3321 | Normal objectives; no event gate | Script without dispatcher | `quest_start_scripts:3321`: `no-classic-import-dispatcher` |
| 3366 | Normal objectives; no event gate | No grant source located | No SQL command 7, quest-complete spell effect or quest reference in the pinned script sources was located. Source grant remains unresolved. |
| 3367 | Normal objectives; no event gate | Script without dispatcher | `generic_scripts:336700`: `no-translated-event-starts-script` |
| 3377 | Normal objectives; no event gate | Script without dispatcher | `gossip_scripts:1286`: `no-classic-import-dispatcher` |
| 3382 | Normal objectives; no event gate | Refused SQL | `generic_scripts:33831`: `script:33831:command-flags-or-swap` |
| 3441 | Normal objectives; no event gate | Script without dispatcher | `gossip_scripts:1321`: `no-classic-import-dispatcher` |
| 3453 | Normal objectives; no event gate | Script without dispatcher | `quest_start_scripts:3453`: `no-classic-import-dispatcher` |
| 3525 | Normal objectives; no event gate | C++ script | `src/scripts/kalimdor/the_barrens/razorfen_downs/razorfen_downs.cpp:37` (quest constant or credit call) |
| 3625 | Normal objectives; no event gate | Script without dispatcher | `quest_start_scripts:3625`: `no-classic-import-dispatcher` |
| 3702 | Normal objectives; no event gate | Script without dispatcher | `gossip_scripts:1563`: `no-classic-import-dispatcher` |
| 3821 | Normal objectives; no event gate | Script without dispatcher | `gossip_scripts:2211`: `no-classic-import-dispatcher` |
| 3982 | Normal objectives; no event gate | Script without dispatcher | `generic_scripts:398201`: `no-translated-event-starts-script` |
| 4001 | Normal objectives; no event gate | Script without dispatcher | `gossip_scripts:1823`: `no-classic-import-dispatcher` |
| 4022 | Normal objectives; no event gate | Script without dispatcher | `gossip_scripts:4022`: `no-classic-import-dispatcher` |
| 4121 | Normal objectives; no event gate | C++ script | `src/scripts/eastern_kingdoms/burning_steppes/burning_steppes.cpp:65` (quest constant or credit call) |
| 4185 | Normal objectives; no event gate | Script without dispatcher | `gossip_scripts:60402`: `no-classic-import-dispatcher` |
| 4224 | Normal objectives; no event gate | Script without dispatcher | `gossip_scripts:2064`: `no-classic-import-dispatcher` |
| 4245 | Normal objectives; no event gate | C++ script | `src/scripts/kalimdor/ungoro_crater/ungoro_crater.cpp:43` (quest constant or credit call) |
| 4261 | Normal objectives; no event gate | C++ script | `src/scripts/kalimdor/felwood/felwood.cpp:341` (quest constant or credit call) |
| 4265 | Normal objectives; no event gate | Script without dispatcher | `generic_scripts:42653`: `no-translated-event-starts-script`; `quest_start_scripts:42651`: `no-classic-import-dispatcher` |
| 4285 | Normal objectives; no event gate | Script without dispatcher | `gossip_scripts:2177`: `no-classic-import-dispatcher` |
| 4287 | Normal objectives; no event gate | Script without dispatcher | `gossip_scripts:2178`: `no-classic-import-dispatcher` |
| 4288 | Normal objectives; no event gate | Script without dispatcher | `gossip_scripts:2179`: `no-classic-import-dispatcher` |
| 4322 | Normal objectives; no event gate | C++ script | `src/scripts/eastern_kingdoms/burning_steppes/blackrock_depths/blackrock_depths.h:89` (quest constant or credit call) |
| 4342 | Normal objectives; no event gate | Script without dispatcher | `gossip_scripts:1823`: `no-classic-import-dispatcher` |
| 4491 | Normal objectives; no event gate | C++ script | `src/scripts/kalimdor/ungoro_crater/ungoro_crater.cpp:152` (quest constant or credit call) |
| 4506 | Normal objectives; no event gate | Script without dispatcher | `gossip_scripts:2853`: `no-classic-import-dispatcher` |
| 4734 | Event requirement; item use credit spell | C++ spell effect | `spell_template:16028`, effect 2: quest-complete effect 16; `SpellEffects.cpp:EffectQuestComplete` |
| 4770 | Normal objectives; no event gate | C++ script | `src/scripts/kalimdor/thousand_needles/thousand_needles.cpp:144` (quest constant or credit call) |
| 4771 | Event requirement; item use credit spell | C++ spell effect | `spell_template:17045`, effect 1: quest-complete effect 16; `SpellEffects.cpp:EffectQuestComplete` |
| 4786 | Normal objectives; no event gate | Script without dispatcher | `quest_start_scripts:4786`: `no-classic-import-dispatcher` |
| 4866 | Normal objectives; no event gate | Script without dispatcher | `gossip_scripts:2802`: `no-classic-import-dispatcher` |
| 4901 | Normal objectives; no event gate | Script without dispatcher | `generic_scripts:490101`: `no-translated-event-starts-script` |
| 4904 | Normal objectives; no event gate | C++ script | `src/scripts/kalimdor/thousand_needles/thousand_needles.cpp:45` (quest constant or credit call) |
| 4941 | Normal objectives; no event gate | Script without dispatcher | `gossip_scripts:2902`: `no-classic-import-dispatcher` |
| 4964 | Normal objectives; no event gate | Script without dispatcher | `quest_start_scripts:4964`: `no-classic-import-dispatcher` |
| 4966 | Normal objectives; no event gate | Refused SQL | `generic_scripts:49661`: `script:49661:condition:118` |
| 4975 | Normal objectives; no event gate | Script without dispatcher | `quest_start_scripts:4975`: `no-classic-import-dispatcher` |
| 5088 | Event requirement; item use credit spell | C++ spell effect | `spell_template:16996`, effect 2: quest-complete effect 16; `SpellEffects.cpp:EffectQuestComplete`; `spell_template:20269`, effect 2: quest-complete effect 16; `SpellEffects.cpp:EffectQuestComplete`; `spell_template:20513`, effect 2: quest-complete effect 16; `SpellEffects.cpp:EffectQuestComplete` |
| 5096 | Event requirement; item use credit spell | C++ spell effect | `spell_template:16989`, effect 3: quest-complete effect 16; `SpellEffects.cpp:EffectQuestComplete` |
| 5126 | Normal objectives; no event gate | Script without dispatcher | `gossip_scripts:5126`: `no-classic-import-dispatcher` |
| 5203 | Normal objectives; no event gate | C++ script | `src/scripts/kalimdor/felwood/felwood.cpp:142` (quest constant or credit call) |
| 5321 | Normal objectives; no event gate | C++ script | `src/scripts/kalimdor/darkshore/darkshore.cpp:55` (quest constant or credit call) |
| 5713 | Normal objectives; no event gate | Refused SQL | `generic_scripts:571302`: `script:571302:command:20:parameters` |
| 5727 | Normal objectives; no event gate | Script without dispatcher | `gossip_scripts:66`: `no-classic-import-dispatcher` |
| 5742 | Normal objectives; no event gate | Script without dispatcher | `gossip_scripts:3681`: `no-classic-import-dispatcher` |
| 5821 | Normal objectives; no event gate | C++ script | `src/scripts/kalimdor/desolace/desolace.cpp:541` (quest constant or credit call) |
| 5929 | Normal objectives; no event gate | Script without dispatcher | `gossip_scripts:3884`: `no-classic-import-dispatcher` |
| 5930 | Normal objectives; no event gate | Script without dispatcher | `gossip_scripts:3885`: `no-classic-import-dispatcher` |
| 5943 | Normal objectives; no event gate | C++ script | `src/scripts/kalimdor/desolace/desolace.cpp:540` (quest constant or credit call) |
| 5944 | Normal objectives; no event gate | Refused SQL | `generic_scripts:6611`: `script:6611:command:71:parameters` |
| 6001 | Normal objectives; no event gate | Script without dispatcher | `gossip_scripts:386201`: `no-classic-import-dispatcher` |
| 6002 | Normal objectives; no event gate | Script without dispatcher | `gossip_scripts:386202`: `no-classic-import-dispatcher` |
| 6061 | Event requirement; taming rod credit spell | C++ spell effect | `spell_template:19678`, effect 2: quest-complete effect 16; `SpellEffects.cpp:EffectQuestComplete` |
| 6062 | Event requirement; taming rod credit spell | C++ spell effect | `spell_template:19681`, effect 2: quest-complete effect 16; `SpellEffects.cpp:EffectQuestComplete` |
| 6063 | Event requirement; taming rod credit spell | C++ spell effect | `spell_template:19684`, effect 2: quest-complete effect 16; `SpellEffects.cpp:EffectQuestComplete` |
| 6064 | Event requirement; taming rod credit spell | C++ spell effect | `spell_template:19677`, effect 2: quest-complete effect 16; `SpellEffects.cpp:EffectQuestComplete` |
| 6082 | Event requirement; taming rod credit spell | C++ spell effect | `spell_template:19683`, effect 2: quest-complete effect 16; `SpellEffects.cpp:EffectQuestComplete` |
| 6083 | Event requirement; taming rod credit spell | C++ spell effect | `spell_template:19682`, effect 2: quest-complete effect 16; `SpellEffects.cpp:EffectQuestComplete` |
| 6084 | Event requirement; taming rod credit spell | C++ spell effect | `spell_template:19676`, effect 2: quest-complete effect 16; `SpellEffects.cpp:EffectQuestComplete` |
| 6085 | Event requirement; taming rod credit spell | C++ spell effect | `spell_template:19597`, effect 2: quest-complete effect 16; `SpellEffects.cpp:EffectQuestComplete` |
| 6087 | Event requirement; taming rod credit spell | C++ spell effect | `spell_template:19679`, effect 2: quest-complete effect 16; `SpellEffects.cpp:EffectQuestComplete` |
| 6088 | Event requirement; taming rod credit spell | C++ spell effect | `spell_template:19680`, effect 2: quest-complete effect 16; `SpellEffects.cpp:EffectQuestComplete` |
| 6101 | Event requirement; taming rod credit spell | C++ spell effect | `spell_template:19685`, effect 2: quest-complete effect 16; `SpellEffects.cpp:EffectQuestComplete` |
| 6102 | Event requirement; taming rod credit spell | C++ spell effect | `spell_template:19686`, effect 2: quest-complete effect 16; `SpellEffects.cpp:EffectQuestComplete` |
| 6132 | Normal objectives; no event gate | C++ script | `src/scripts/kalimdor/desolace/desolace.cpp:58` (quest constant or credit call) |
| 6403 | Normal objectives; no event gate | C++ script | `src/scripts/eastern_kingdoms/stormwind_city/quest_stormwind_rendezvous.h:85` (quest constant or credit call) |
| 6482 | Normal objectives; no event gate | C++ script | `src/scripts/kalimdor/ashenvale/ashenvale.cpp:38` (quest constant or credit call) |
| 6523 | Normal objectives; no event gate | Script without dispatcher | `generic_scripts:652302`: `no-translated-event-starts-script` |
| 6544 | Normal objectives; no event gate | C++ script | `src/scripts/kalimdor/ashenvale/ashenvale.cpp:125` (quest constant or credit call) |
| 6566 | Normal objectives; no event gate | Script without dispatcher | `gossip_scripts:3670`: `no-classic-import-dispatcher` |
| 6622 | Normal objectives; no event gate | C++ script | `src/scripts/world/npcs_special.cpp:140` (quest constant or credit call) |
| 6624 | Normal objectives; no event gate | C++ script | `src/scripts/world/npcs_special.cpp:141` (quest constant or credit call) |
| 6627 | Normal objectives; no event gate | Script without dispatcher | `gossip_scripts:72`: `no-classic-import-dispatcher` |
| 6628 | Normal objectives; no event gate | Script without dispatcher | `gossip_scripts:74`: `no-classic-import-dispatcher` |
| 6641 | Normal objectives; no event gate | Refused SQL | `generic_scripts:66414`: `script:66414:source-despawn-before-later-commands` |
| 6847 | Normal objectives; no event gate | No grant source located | No SQL command 7, quest-complete spell effect or quest reference in the pinned script sources was located. Source grant remains unresolved. |
| 6848 | Normal objectives; no event gate | No grant source located | No SQL command 7, quest-complete spell effect or quest reference in the pinned script sources was located. Source grant remains unresolved. |
| 6981 | Normal objectives; no event gate | Script without dispatcher | `gossip_scripts:21`: `no-classic-import-dispatcher` |
| 7001 | Normal objectives; no event gate | Script without dispatcher | `gossip_scripts:5261`: `no-classic-import-dispatcher`; `src/scripts/battlegrounds/battleground_alterac.cpp:1251` (quest constant or credit call) |
| 7027 | Normal objectives; no event gate | Script without dispatcher | `gossip_scripts:5283`: `no-classic-import-dispatcher`; `src/scripts/battlegrounds/battleground_alterac.cpp:1267` (quest constant or credit call) |
| 7046 | Normal objectives; no event gate | C++ script | `src/scripts/kalimdor/desolace/maraudon/boss_celebras_the_cursed.cpp:48` (quest constant or credit call) |
| 7141 | Normal objectives; no event gate | C++ spell effect | `spell_template:23658`, effect 2: quest-complete effect 16; `SpellEffects.cpp:EffectQuestComplete` |
| 7142 | Normal objectives; no event gate | C++ spell effect | `spell_template:23658`, effect 1: quest-complete effect 16; `SpellEffects.cpp:EffectQuestComplete` |
| 7481 | Normal objectives; no event gate | Script without dispatcher | `gossip_scripts:574302`: `no-classic-import-dispatcher` |
| 7482 | Normal objectives; no event gate | Script without dispatcher | `gossip_scripts:574301`: `no-classic-import-dispatcher` |
| 7622 | Normal objectives; no event gate | C++ script | `src/scripts/eastern_kingdoms/eastern_plaguelands/eastern_plaguelands.cpp:73` (quest constant or credit call) |
| 7843 | Event requirement; item use credit spell | C++ spell effect | `spell_template:23514`, effect 2: quest-complete effect 16; `SpellEffects.cpp:EffectQuestComplete` |
| 8114 | Event requirement; Arathi Basin credit | C++ spell effect | `spell_template:24061`, effect 1: quest-complete effect 16; `SpellEffects.cpp:EffectQuestComplete` |
| 8115 | Event requirement; Arathi Basin credit | C++ spell effect | `spell_template:24064`, effect 1: quest-complete effect 16; `SpellEffects.cpp:EffectQuestComplete` |
| 8121 | Event requirement; Arathi Basin credit | C++ spell effect | `spell_template:24061`, effect 2: quest-complete effect 16; `SpellEffects.cpp:EffectQuestComplete` |
| 8122 | Event requirement; Arathi Basin credit | C++ spell effect | `spell_template:24064`, effect 2: quest-complete effect 16; `SpellEffects.cpp:EffectQuestComplete` |
| 8149 | Normal objectives; no event gate | C++ spell effect | `spell_template:24105`, effect 2: quest-complete effect 16; `SpellEffects.cpp:EffectQuestComplete`; `spell_template:24106`, effect 2: quest-complete effect 16; `SpellEffects.cpp:EffectQuestComplete`; `spell_template:24107`, effect 2: quest-complete effect 16; `SpellEffects.cpp:EffectQuestComplete`; `spell_template:24108`, effect 2: quest-complete effect 16; `SpellEffects.cpp:EffectQuestComplete` |
| 8150 | Normal objectives; no event gate | C++ spell effect | `spell_template:24101`, effect 2: quest-complete effect 16; `SpellEffects.cpp:EffectQuestComplete`; `spell_template:24102`, effect 2: quest-complete effect 16; `SpellEffects.cpp:EffectQuestComplete`; `spell_template:24103`, effect 2: quest-complete effect 16; `SpellEffects.cpp:EffectQuestComplete`; `spell_template:24104`, effect 2: quest-complete effect 16; `SpellEffects.cpp:EffectQuestComplete` |
| 8240 | Event requirement; item use credit spell | C++ spell effect | `spell_template:24377`, effect 3: quest-complete effect 16; `SpellEffects.cpp:EffectQuestComplete` |
| 8305 | Normal objectives; no event gate | Script without dispatcher | `quest_start_scripts:8305`: `no-classic-import-dispatcher`; `spell_template:25201`, effect 1: quest-complete effect 16; `SpellEffects.cpp:EffectQuestComplete` |
| 8373 | Event requirement; item use credit spell | C++ spell effect | `spell_template:24973`, effect 3: quest-complete effect 16; `SpellEffects.cpp:EffectQuestComplete` |
| 8447 | Normal objectives; no event gate | C++ script | `src/scripts/kalimdor/moonglade/moonglade.cpp:49` (quest constant or credit call) |
| 8519 | Normal objectives; no event gate | C++ script | `src/scripts/kalimdor/silithus/silithus.cpp:1090` (quest constant or credit call) |
| 8736 | Normal objectives; no event gate | C++ script | `src/scripts/kalimdor/moonglade/moonglade.cpp:48` (quest constant or credit call) |
| 8746 | Normal objectives; no event gate | Script without dispatcher | `gossip_scripts:6763`: `no-classic-import-dispatcher` |
| 8762 | Normal objectives; no event gate | Script without dispatcher | `gossip_scripts:6763`: `no-classic-import-dispatcher` |
| 8868 | Normal objectives; no event gate | C++ spell effect | `spell_template:26394`, effect 1: quest-complete effect 16; `SpellEffects.cpp:EffectQuestComplete` |
| 9051 | Event requirement; item use credit spell | C++ spell effect | `spell_template:7211`, effect 2: quest-complete effect 16; `SpellEffects.cpp:EffectQuestComplete` |
