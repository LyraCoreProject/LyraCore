# Fresh quest runtime evidence

The scoring revision is `bc966a53a535e0057108069ecff39aed8a6cd3d0`. Its shared Wasm is 33,347,025 bytes with SHA-256 `8a4673e577ae5003eac690b447a9b5a552c7875e3070d1895679c85ff159435a`. The build enabled `conformance_test_fixture`. Its gated entry reducer and projection tables were present at runtime. [Import hashes](import.json) and [pack hashes](packs.tsv) supersede the rehearsal for this run.

## Initial setup checks

Each case starts with a separate disposable database. The [loader attempts](loader.tsv) stopped before login. The corrected loader uses the importer's first-batch ownership rules, sends the relay catalogue as a single unit and includes its template and aura dependencies. The [initial run](initial.tsv) attempted all 100 returning logins. It captured 93 complete opening windows. Three single-stack checks rejected split grants, three objective checks used the wrong inventory for prerequisite quests, and one staged log lacked the reference reputation grant. These seven stops and the additional differences found on inspection require another opening check. None of these attempts sent quest input or contributed a score.

Every digest is SHA-256 of the original bytes. The loaded digest covers the exact per-case row stream projected from the common import. The connected and before-input digests cover the separate database readbacks specified by the [login protocol](../login.md). The opening digest covers decoded login packets and fixture bindings. The final column identifies each test log. A dash means that the check stopped before producing that artifact.

## Final pre-input checks

[Second pass](attempt2.tsv) and [final readbacks](final.tsv) record 100 draws. After the second pass, 13 were checked again. Six restore hidden energy from the player creation packet before its first regeneration tick. Three include the first quiver slot in the recorded inventory. Two include prerequisite profession spell ranks and book successors from the same import. One restores an existing aura with 27,795 ms remaining. One restores nine nearby attackers seen in both recordings, with the importer’s creature, spell, AI and loot dependencies. These were all opening-only runs. No quest request was sent until every draw had been checked.

[Admission records](approval.tsv) include the recorded inventory fixture hash and the approved opening hash. The latter binds the Wasm, loaded stream, scenario and trace hashes to the checked player and fixture state. A separate disposable run repeats the login checks and validates the admission record before its first request. It reserves a unique attempt for that draw before forwarding gameplay. A changed opening stops before the reservation.

All 100 returned with the cinematic over and no undetectable deadline. Skill descriptors differed on 41 draws, including class defaults added by `crates/lyracore-protocol/src/codec/entity.rs:176,324`. In 18 non-warrior openings field 30, the unused rage maximum, read 0 instead of 1000. These login observations remain separate. A consequence during the quest counts under the frozen scoring rules. The other findings distinguish creature level rolls, movement and unit flags from changes during the login window. For the three early attacks, initial player health matched before a fixture creature hit the player. Keep those attacks and their consequences in the evidence.

## Timing stops

The [protocol](../protocol.md) treats incomplete observations and ambiguous reference evidence as unresolved. The [variation amendment](../reference-variation.md) requires a contradiction before a timing difference can establish failure. The first valid comparison is final, so neither rule permits retrying a valid but inconclusive window.

* Draw 5 ends its 500 ms reward window exactly when Core reports field 26 at 80. Neither recording shows this tick. The trace ends before the 100 ms tolerance beyond the boundary can be checked.
* Draw 8 has a 500 ms reward window. Both recordings include the start of spell 25770. Its quest-end script has a one-second delay. The reference schedules on whole game seconds in `Maps/Map.cpp:2540`. Seeing the cast within 500 ms is possible. Its absence in that window cannot establish that the deadline was missed.

## Replacement object correction

The initial draw 17 pack omitted the template, query and script-start rows emitted for a reward replacement referenced in Module code. The invalid attempt and one diagnostic both lost the world session. The diagnostic recorded a CREATE failure for the missing template and a native disconnect during reward processing. The WebSocket stayed open until client teardown. The [attempt digests](corrections.tsv) retain both of those attempts, both repaired openings and both comparisons. The template-only repair produced the reward and replacement but no destruction. The isolated spawn had zero placement delays. Restoring the imported 3595/3595 seconds restored the destroy. Only this last comparison counts. The replacement faction still differs as detailed in the [placement audit](score.md#placement-and-lifetime-audit).

The spawn check covered 100 packs against both captures, the source dependency lists, spell summons and the scripted replacements. Later visibility of ordinary road spawns was checked separately from new summons.

## Spell focus and terrain

Draw 51 initially failed during use with result 2, reason 94, argument 1324. This requires a nearby spell focus. The template was present but its placement was absent. The same issue affected draw 91, identified before input. The corrected packs include the emitted focus placements and the pinned importer's terrain cells at each site. Draw 91 had a second placement above the first, added before admission. The other remaining positions were in empty map slices. The [corrections](corrections.tsv) preserve the opening checks, invalid attempt and pack digests. The earlier opening table still describes the original packs.

The [retained log hashes](logs.tsv) cover available standalone and Module logs. Standalone retention began during the sixth batch. A dash means the log was unavailable. Draw 86 stopped before input on a health change. Its character started at 199 health in both runs. Opcode 330 accounted for 6 damage in the check and 10 in the stopped run. For the two remaining openings with incoming melee, admission checks the initial health, attacking actor, victim and resulting health after the logged hit. Quest inputs remain gated on the other opening fields.

## Unresolved combat

Draw 28 has nine nearby attackers during the item start and reward. Its two captures disagree about which attacks landed and which casts were already in progress. The first has six starts and three releases of spell 20822 after opening. The second has one start and five releases. Core has six starts of 20822 and five starts and releases of 12544. Inventory, money and reward checks agree. The [combat rule](../reference-variation.md) requires an eligible sequence per actor, including the cooldowns and contact that led to those choices. The captures do not establish that history. This draw remains blocked and has no second Core attempt.

## Dependency and database audit

The [pack audit](dependency-audit.tsv) uses the [sample tools at 8ef0ada06](https://github.com/LyraCoreProject/LyraCore/tree/8ef0ada06/conformance/census/samples/results/packs) with the scoring revision's full importer output. The `input_sha256` column identifies the pack after any object and focus corrections. The `expanded_sha256` column identifies the offline check pack. Neither hash replaces a prior attempt. Each table count is the number of additional primary keys, including unused alternatives. Counts repeat across draws.

The builder ran `dependencies.expand` with both reference files, every staged spell, item and loot row, and the imported stance links. The lookup translates the importer’s `p_0` and `p_0_kind` column names into the helper’s operand names. It retains the importer's original row bytes. Before serialization, `dependencies.write_check` recorded expected keys. At the end of each disposable seed the shared `readback.inc` selected the actual keys, checked that every expected key was present, then recorded counts. The readback digest covers the counts. The expected-key digest covers the primary keys. These checks establish presence only. Each audit stopped before login and sent no gameplay input.

All packs reached the same 11 dangling spell references through the wider catalog. None of those eleven spell headers is present in the reference World through build 5875. No row was synthesized. Comparing the additional keys with visible casts, item entries, loot and property IDs in the recorded packets found no newly supplied visible spell or item. That comparison cannot detect an implicit effect which never emitted a packet.

The importer supplies the hidden Battle Stance passive 21156 from form 17. The original packs omitted it. The effect is a 20% threat reduction. Of the 82 warriors, 73 had no combat packets in the quest interval. Eight killed targets with a single hit each and had the same decisive damage versus death ordering failure. The remaining draw is the unresolved multi-actor combat case. No quest pass depends on an assumption about competing threat. This omission is separate from the login skill and rage fields.

All 100 expanded packs passed 3,604,914 key-presence checks in total, counting repeated keys in separate databases. The post-comparison audit does not certify the original packs as complete. Only the taming correction used the fully expanded pack for gameplay. The reward replacement and spell-focus fixes used their separately recorded pack versions. The [score report](score.md#effect-of-the-setup-corrections) distinguishes the original observations and corrected results.
