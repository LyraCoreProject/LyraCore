# vmangos import floors

These floors use the production-plan census at vmangos commit
`464179081673cfd240f7ffe7f0daf96bca0b5a70`, patch 10 and client build 5875.
They test for missing content. They do not establish gameplay parity.

`importer/scripts/vmangos.lock` now names the later commit
`ead6b75560daf600249b8a91ca2e7c2ccbbbabb5`. There the Deadmines have 209 placed creature spawns
and 77 GameObjects. In a dry run, the other counts that changed also stay above their floors.

The floor values are the `FLOOR_*` variables in `importer/scripts/import-manifest.sh`. The complete
catalogue floors apply to every profile:

| Floor | Census count and reason |
| --- | --- |
| SPELL_TOTAL | 22,381 selected spells; detect a partial catalogue. |
| SPELL_CHAIN | 1,586 rank links; detect missing build-selected ranks. |
| SPELL_LEARN | All seven dependent spells are required. |
| SPELL_PROC_EVENT | 199 proc rows; allow small source revisions. |
| AREA_TRIGGERS | 449 selected trigger volumes. |
| TAXI_NODES | 85 source nodes; exclude the two reserved fixture nodes. |
| GAMEOBJECT_CHEST_LOOT | 13,851 expanded rows; chest templates are global. |
| FISHING_LOOT | 2,484 rows across all selected fishing zones. |
| CREATURE_CHARM_SPELLS | 2,638 `creature_charm_spells` rows at patch 10 for 1,367 creature entries; without them a charmed creature's bar holds no spell. |
| ONKILL_REPUTATION | 640 creature entries with `creature_onkill_reputation` rows at patch 10; without them a kill changes no reputation. |
| REPUTATION_SPILLOVER | All 7 `reputation_spillover_template` rows; without them a reputation change reaches no related faction. |
| PAGE_TEXTS | 1,257 `page_text` rows; without them a book, plaque or letter reads "Item page missing.". |
| ITEM_WRAPPERS | All nine `item_template` rows with a `wrapped_gift`; without them nothing can be gift wrapped. |
| PET_CREATE_SPELLS | 339 pet entries: 332 creature templates whose `pet_spell_list_id` selects one of 315 `pet_spell_data` lists, and 7 `petcreateinfo_spell` rows. The 379 source rows of `pet_spell_data` count every client build. |
| PET_LEVEL_STATS | 483 `pet_levelstats` rows; without them a demon keeps its template's level. |

The Deadmines checks run only when the profile includes map 36:

| Floor | Census count and reason |
| --- | --- |
| DEADMINES_CREATURE_SPAWNS | 207 placed spawns after patch selection. |
| DEADMINES_GAMEOBJECTS | 75 placed GameObjects, including doors and chests; 46 are pool members. |

`alliance-single` and `full-world` use the following floors. Each count is from
the smaller Alliance profile. Other profiles retain their presence or corridor
floors because the census below does not measure their scope.

| Floor | Alliance count and reason |
| --- | --- |
| TRAINER_OFFERINGS_CLASS | 13,529 offerings from selected trainer links. |
| TRAINER_OFFERINGS_PROFESSION | 224 profession offerings. |
| GATHER_NODE_GO | The query counts all 13,636 GameObjects written, including 2,497 gather nodes. |
| QUEST_GIVER_RELATIONS | 2,366 selected creature-to-quest relations. |
| QUESTS_L6_10 | 181 quests in the level band. |
| QUESTS_L10_20 | 386 quests in the level band. |
| QUESTS_CHAINED | 598 quests with a next quest. |
| CONTINENT_SPAWNS | The CLI checks both continents against this floor. Map 0 has 8,663 source spawns and map 1 has 4,664, so the smaller map sets the margin. Runtime population copies are excluded from these counts. |
| VENDORS | 4,195 vendor offerings. |
| SPELL_LIST_TEMPLATES | About 419 templates with a Spell List: one link row for each template that had a primary cast row. It replaces CASTER_CAST_ROWS; the casts family writes no cast row. |
| SPELL_LIST_SLOTS | About 600 Spell List slots: the 610 slots of the selected templates, less the slots of lists two templates share. It replaces ROTATION_ROWS, which counted the retired rotation translation. |
| PICKPOCKET_LOOT | 1,266 rows linked to selected creatures. |
| SKINNING_LOOT | 515 rows linked to selected creatures. |

The slot checks are the Geomancer Fireball (list 4760, spell 20793), Knuckleduster Pummel
(list 4490, spell 12555), Pillager (list 5890, Fireball 19816) and Imp (list 4160, Firebolt 3110)
variables in the script. vmangos gives the Geomancer one spell slot and no Frost Armor rotation.

The GameObject floors count what the import wrote: static objects plus pool members. A pool roll
shows only some members, so counting `game_gameobject` alone would fall below the floor.

Terrain, navigation, live-creature coverage, start positions, reserved taxi
fixtures and the remaining presence checks keep their existing floors. Planned
rows cannot establish live entity counts or terrain coverage.
