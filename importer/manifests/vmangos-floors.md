# vmangos import floors

These floors use the production-plan census at vmangos commit
`464179081673cfd240f7ffe7f0daf96bca0b5a70`, patch 10 and client build 5875.
They test for missing content. They do not establish gameplay parity.

The complete catalogue floors apply to every profile:

| Floor | Old | New | Census count and reason |
| --- | ---: | ---: | --- |
| SPELL_TOTAL | 8,000 | 22,000 | 22,381 selected spells; detect a partial catalogue. |
| SPELL_CHAIN | 300 | 1,500 | 1,586 rank links; detect missing build-selected ranks. |
| SPELL_LEARN | 5 | 7 | All seven dependent spells are required. |
| SPELL_PROC_EVENT | 100 | 190 | 199 proc rows; allow small source revisions. |
| AREA_TRIGGERS | 400 | 440 | 449 selected trigger volumes. |
| TAXI_NODES | 1 | 80 | 85 source nodes; exclude the two reserved fixture nodes. |
| GAMEOBJECT_CHEST_LOOT | 1 | 12,000 | 13,851 expanded rows; chest templates are global. |
| FISHING_LOOT | 1 | 2,200 | 2,484 rows across all selected fishing zones. |
| PET_CREATE_SPELLS | none | 330 | 339 pet entries: 332 creature templates whose `pet_spell_list_id` selects one of 315 `pet_spell_data` lists, and 7 `petcreateinfo_spell` rows. The 379 source rows of `pet_spell_data` count every client build. |
| PET_LEVEL_STATS | none | 470 | 483 `pet_levelstats` rows; without them a demon keeps its template's level. |

The Deadmines checks run only when the profile includes map 36:

| Floor | Old | New | Census count and reason |
| --- | ---: | ---: | --- |
| DEADMINES_CREATURE_SPAWNS | 100 | 180 | 207 placed spawns after patch selection. |
| DEADMINES_GAMEOBJECTS | 3 | 65 | 75 placed GameObjects, including doors and chests; 46 are pool members. |

`alliance-single` and `full-world` use the following floors. Each count is from
the smaller Alliance profile. Other profiles retain their presence or corridor
floors because the census below does not measure their scope.

| Floor | Previous slice floor | New | Alliance count and reason |
| --- | ---: | ---: | --- |
| TRAINER_OFFERINGS_CLASS | 1 | 12,000 | 13,529 offerings from selected trainer links. |
| TRAINER_OFFERINGS_PROFESSION | 1 | 200 | 224 profession offerings. |
| GATHER_NODE_GO | 1 | 12,000 | The query counts all 13,636 GameObjects written, including 2,497 gather nodes. |
| QUEST_GIVER_RELATIONS | 1 | 2,000 | 2,366 selected creature-to-quest relations. |
| QUESTS_L6_10 | 1 | 160 | 181 quests in the level band. |
| QUESTS_L10_20 | 1 | 340 | 386 quests in the level band. |
| QUESTS_CHAINED | 1 | 530 | 598 quests with a next quest. |
| CONTINENT_SPAWNS | 100 | 4,200 | The CLI checks both continents against this floor. Map 0 has 8,663 source spawns and map 1 has 4,664, so the smaller map sets the margin. Runtime population copies are excluded from these counts. |
| VENDORS | 1 | 3,500 | 4,195 vendor offerings. |
| SPELL_LIST_TEMPLATES | 1 | 350 | About 419 templates with a Spell List: one link row for each template that had a primary cast row. It replaces CASTER_CAST_ROWS; the casts family writes no cast row. |
| SPELL_LIST_SLOTS | none | 500 | About 600 Spell List slots: the 610 slots of the selected templates, less the slots of lists two templates share. It replaces ROTATION_ROWS, which counted the retired rotation translation. |
| PICKPOCKET_LOOT | 1 | 1,100 | 1,266 rows linked to selected creatures. |
| SKINNING_LOOT | 1 | 450 | 515 rows linked to selected creatures. |

The single-row Geomancer and Frost Armor rotation checks became a Geomancer
Fireball slot check (list 4760, spell 20793) and a Knuckleduster Pummel slot check
(list 4490, spell 12555). vmangos gives the Geomancer one spell slot and no Frost Armor
rotation. The Pillager check requires list 5890 with Fireball 19816, and the Imp check
list 4160 with Firebolt 3110.

The GameObject floors count what the import wrote: static objects plus pool members. A pool roll
shows only some members, so counting `game_gameobject` alone would fall below the floor.

Terrain, navigation, live-creature coverage, start positions, reserved taxi
fixtures and the remaining presence checks keep their existing floors. Planned
rows cannot establish live entity counts or terrain coverage.
