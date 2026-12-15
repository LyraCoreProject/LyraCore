# Static quest audit · COMBINED24

The comparison uses patch 10, build 5875 of d9173eca3ea08dd985c52dabbcc826898d1d0b77 and the full World JSONL and relay export of 9a998f8591c14a96d625aed002e5939fefeed5d7. No gameplay was replayed. counts.tsv counts rows or field projections. differences.tsv retains keys and expected and emitted values. Parent rows, their children and overlapping checks must not be summed.

## Population and transactions

* 4,226 of 4,433 quest templates emitted. Of 207 missing, 178 have no active creature or object end and 29 have one. missing-quests.tsv lists them and the affected awards. All 42,260 strings on common templates compare byte for byte after decoding the database and JSON, with NULL treated as empty. All 204 greetings match.
* Missing creature starts and ends total 76 and 73, of which 47 and 44 refer to retained quests. Two object starts and two ends are also missing for retained quests. These are C24 counts, before template-only relations landed.
* Absent parent quests account for 15 actor, 101 delivery, three reputation objectives, 43 guaranteed and ten choice reward rows, 182 flags and six spillover masks. All common net payments, maximum-level money, XP, reward reputation values, spell IDs, source items and item counts match. Nine nonzero mail delays have no source mail template. Five raw cast requirements have no creature or object target. All 21 targeted casts match. context.tsv lists exceptions.
* All 4,834 named quest item templates and durations and 1,544 item spell slots match. All area objectives and 449 area-trigger shapes match. The 35 common exploration rows not emitted as event requirements use area triggers. All 176 remaining common event requirements match. Event quest links match. The export also has 16 disabled schedules outside the active patch filter.

## Scripts, effects and objects

* edges.tsv accounts for every start and end reference. Three start and three end pointers have no source commands. The compiler emitted 665 of 666 start commands, all 1,696 end commands and 514 of 522 gossip commands. Script 42650 has no start relay. Four gossip definitions 15342, 15343, 15344 and 15366 explain all 30 absent menu/script pairs. Compare by menu and script because runtime option indices are dense. Greeting edges match. Generic relays lose six commands. commands.tsv checks presence, multiplicity, delay, priority and source ordinal, with selected primary operands checked. Equal-priority source order is not a runtime ordering guarantee. Compiled text is supplied for inspecting semantics. This is not a proof of bytecode equivalence.
* All 1,839 button, chest, focus and goober links and target templates exist. All 327 nonzero trap spells match. The other 184 traps have zero source spell.
* Follow quest, quest item, trap, script cast and quest credit spells through trigger closure. Of 1,934 referenced IDs, 29731 is absent from the source and all 1,933 source spells are present. Fourteen first target selectors differ, two effect slots are absent and nine extra. Trigger 1515 slot 1 changes 13535 to 13481 and 12 additional trigger edges appear. All 307 database destinations and 1,008 scripted targets match. selectors.tsv gives both source target codes, compiled target type and destination selectors for each active slot. 580 rows take a special mapping relative to the ordinary unit selector. This flags review work, not 580 defects. Cast-time selection and hardcoded overrides need separate checks.

## Source follow-up

The 16 extra schedules are expected. At the reference revision, GameEventMgr.cpp lines 183 and 239–240 read the schedules and disable out-of-patch events. At patch 10, 42651 has superseded 42650 since patch 5. No active object menu links to the four retired flower script groups. These raw differences remain in the audit for traceability.
