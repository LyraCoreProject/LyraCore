# GameObject import audit

I compared the patch 10 source with the full World export from COMBINED24 `9a998f8591c14a96d625aed002e5939fefeed5d7` on Argus. This check used no replay. I read each JSONL row, including fields absent from the first row of a family.

| Check | Count | Finding |
| --- | ---: | --- |
| Templates | 9,368 | All present. Type, name, display, size, flags, faction and all 24 query words match. |
| Static placements | 24,076 | GUID, map, entry, position, rotation, state conversion, animation, negative delays and load-only markers match. |
| Pool placements | 32,550 | Membership, parent links, limits, member weights, map, position and rotation match. |
| All placements | 56,626 | No missing, duplicate or extra identities across the two families. Respawn ranges match after separating summoned spawns. |
| Locks | 38 differences | Type 6 trap query word 0 survives. The runtime lock column is zero instead. The Lock.dbc alternatives match after converting skill references. |
| Quest relations | 467 of 471 | Four type 2 links are missing. A second static comparison against the COMBINED26 index found all 471 triples and no extra triples. |
| Loot | 588 source tables | Expanded reference multiplicity, items, counts, quest flags, conditions and chance shares match. For group members the check allows either adjacent whole basis point when splitting fractional shares. |

The audit checked linked object IDs, trap and goober spells, named script bindings, placement and event script roots, and signed event membership including root pools. Script checks establish that the relay exists. They do not test the script's actions.

Three findings come from the source itself. Thirteen type 3 chest templates name loot IDs without patch 10 rows. One type 1 test button links a type 8 spell focus where a trap is expected. One type 6 trap names a spell absent from both the source spell table and the 5875 client table.

The lock difference went to the object owner. The relevant source is GameObjectDefines.h 559–581 and importer/src/world_import.rs 103–106. The later fix still needs verification against a new export.
