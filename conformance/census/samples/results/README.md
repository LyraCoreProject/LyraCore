# First-comparison ledger

The [protocol](../RULES.md) and draw order are frozen at `234716fdd`. The [spell score](spells/README.md) covers all 100 draws. The [two creature scores](creatures/README.md) cover all 100 draws.

The [mismatch list](../mismatches.md) groups confirmed differences by cause. The spell [evidence table](spells/evidence.tsv) preserves identifiers for private evidence without publishing packet captures. All digests use SHA-256.

| Column | Artifact |
| --- | --- |
| frozen | Original TOML at the draw revision |
| recipe | Recording TOML including fixture and observation changes |
| first, repeat | Separate reference captures in capture order |
| seed | SQL for the disposable Core world |
| replay | Tier 1 result of the first valid comparison |
| candidate | Core observations when the transport saved them |
| projection | Parser-compatible recipe when the pinned parser needed a translation |

A dash denotes an absent artifact. Core gameplay stays at `1263a9aefff4a01265a23b80bc06f78b8675cebc`. The reference records source `d9173eca3ea08dd985c52dabbcc826898d1d0b77` and world revision `464179081673cfd240f7ffe7f0daf96bca0b5a70`. The world dump used to seed Core has digest `a8ce8ecc8e9c9d00dfe23321d0763cf8aee19677c836f1e1b9acc15fb1fbd5c9`.

The recorder separates mandatory replies from possible broadcasts, isolates characters spatially, and observes long effects through natural expiry with time queries between windows. The reference recorder retains the first successful capture across interruptions. A repeat that differs needs adjudication. A deterministic violation at the same checkpoint in both references can decide a failure independently of later randomness. No such shortcut establishes a pass.

## Fixture adjudication

The replay transport binds a gameobject or unit for targeted item use by encoding the same target mask and packed GUID as the recording adapter. The pinned parser receives a copy without the extra target key. The projection digest records this translation and the original trace remains intact. The Stratholme postbox comparison uses button 176346, Lock.dbc row 1079 and key 13302. An earlier diagnostic without the button lock was excluded.

For Deadly Poison the Core rogue's starter ammunition occupied two slots. The first attempt selected a hearthstone. The corrected request selected manual 21302 in slot 26 on Core and slot 25 on the reference. The invalid-effect refusal and the opening inventory identify the item independently before the positive action. Bat Costume had no other party member and its reference hit list was empty, so the packet differences there cannot be scored as gameplay failures.

The test adapter assigns profession skill 300 on both sides. For outputs created in different GUID ranges, compare the entry, stack count, owner, creator and backpack slot after mapping the character and created item. Distinguish destruction of reagent objects from batching updates to one object. The timing comparison uses the declared duration in the cast start message, independently of transport latency.

## Audit tables

[Setup changes](setup.tsv) lists the working recipe alongside the original step names. A retry plan is provisional until a pair has been captured. The character moves from the common frozen coordinate to an isolated map 1 position for each session to keep nearby reference fixtures from entering the opening. This is an isolation precaution. The shared [reply changes](../recording.md) follow the packets observed during the pilot. Optional replies become observed broadcasts, including additional enemy casts. Query-time checks allow for elapsed session time across windows. This does not widen gameplay timing tolerances. A difference in the seed or transport after a rejected setup is identified separately.

The first attempts of draws 30 and 31 produced a second stand-state acknowledgement during sit, incoming melee and a successful spell instead of the required refusal. The reference stood the character up. The cooldown control avoids testing the known seated-cast defect on these draws. It was selected from reference evidence before Core replay. Draw 24 remains blocked without evidence of the required incoming critical hit and retaliation. Draw 45's initial comparison log preserves a spell-miss opcode and the absent damage assertion. The recorder rejected the run before writing a full trace. No choice of reference branch is based on the Core result.

[Review by draw](spells/review.tsv) distinguishes the shared findings and follow-on symptoms. [Differences](spells/differences.tsv) includes every reported rule and property difference for the adjudicated spell mismatches. Each side of a missing or extra packet can be represented by its opcode, even when the comparator supplies a field path. A dash denotes absence. Packet indices belong to their individual streams. [Order](spells/order.tsv) lists differing opcode sequences across streams, with consecutive repetitions compressed. It includes incidental traffic and permitted batching. None of these counts is a count of bugs. Raw GUID words can differ under consistent renaming, and a failed prerequisite can invalidate attribution of later differences. Draw 2 predates the separate Core packet export. Its saved report remains authoritative.

The omitted creature template on draw 29 prevents attributing the missing summon events to Core. See the [correction](../mismatches.md#crimson-snake-setup-correction).

## Review of the original seed

The [seed audit](seed-audit.tsv) covers the first 30 scored spells and all three creature pilots. It is a retrospective review of the frozen verdicts. No verdict rests solely on an omitted row. The table identifies the independent evidence and the symptoms withdrawn on 29, 38 and 43. For 22, the template is a button. The [item lock check](https://github.com/LyraCoreProject/LyraCore/blob/1263a9aefff4a01265a23b80bc06f78b8675cebc/module/src/items/lockpicking.rs#L152-L157) requires a goober even with the right key, before the object script can run.

The digest column compares the last pre-audit generator with the original SQL hash. Five setups used earlier generator revisions. Their regenerated SQL is only a reconstruction. Draw 2 also predates candidate export. The opening column compares the saved player fields, spellbook, cooldowns, skills, inventory by slot and visible target records after GUID mapping. These are differences to investigate, including unrelated fixtures, roll-dependent fields and effects of the incomplete login seed. They are not additional confirmed failures. The first comparison and original evidence digests have been retained.

## Importer-backed replays

After the first 30 scored spells and three creature pilots, the exporter takes the frozen importer's table loads for the character, starting outfit and spellbook, fixtures, effect dependencies, summons, scripts and related rows. The [opening check](spells/opening.tsv) runs before the first action. It compares spell and cooldown sets, inventory and charges by slot, skill values, selected player fields and fixture records. An absent numeric update field reads as zero. Skill and inventory tuples retain their packed values. A target row gives the matching reference candidates and the Core unit or object. Reference scenery can be outside the synthetic world, and creature levels can roll independently. Differences in this table need attribution before they can decide a verdict.

The missing player base health field 163 on creation is present even with the level rows supplied. For example, the level 60 warrior has 1689 in both the seed and the reference, versus zero on Core. See [Player.cpp](https://github.com/vmangos/core/blob/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/game/Objects/Player.cpp#L3286) and [Unit.h](https://github.com/vmangos/core/blob/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/game/Objects/Unit.h#L346). This incidental finding does not determine spell verdicts.

For draws 21 and 35 the hunter's quiver and arrows come from the imported outfit. Neither recipe assigns them a slot. [Core's starting grant](https://github.com/LyraCoreProject/LyraCore/blob/1263a9aefff4a01265a23b80bc06f78b8675cebc/module/src/items/ops.rs#L85-L124) falls back to free inventory space because its [equipment mapping](https://github.com/LyraCoreProject/LyraCore/blob/1263a9aefff4a01265a23b80bc06f78b8675cebc/module/src/items/rules.rs#L162-L185) has no quiver slot. The [reference](https://github.com/vmangos/core/blob/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/game/Objects/Player.cpp#L540-L575) equips the bag and makes a second placement pass. Both first replays retain client slot 26. The resulting wrong item is a gameplay failure. Neither draw establishes how Core would behave if the client selected the intended item by its new position.

Draws 63 and 96 require Riding skill 762 at 150. The reference GM command grants the skill with spell 33391. The test-only Core learn command grants the spell, but the [skill grant](https://github.com/LyraCoreProject/LyraCore/blob/1263a9aefff4a01265a23b80bc06f78b8675cebc/module/src/skill.rs#L1023-L1036) handles professions only. The [trainer path](https://github.com/LyraCoreProject/LyraCore/blob/1263a9aefff4a01265a23b80bc06f78b8675cebc/module/src/trainer.rs#L930) supplies Riding separately. Preserve any initial reports lacking the skill as invalid fixture attempts and require 150/150 before judging mount use.

### Opening audit by draw

[Opening audit](spells/opening-audit.tsv) lists skill lines, spellbook and cooldown differences, player fields and independent evidence for each confirmed mismatch. Both opening tables mark the thin seed explicitly. Its extra differences cannot be attributed to gameplay without a separate complete-data check. Draw 2 has no opening export. A diagnostic replay will rebuild all inputs from the importer loads, retaining the first verdicts separately.

Of 97 confirmed mismatches, 96 openings could be checked. All 96 had a skill difference. Only the 29 available thin-seed openings had known-spell or primary attribute and resistance differences (25 with field 154 and four with field 158). All 67 later openings matched the spellbook and fields 150–161. The only cooldown difference was 2457, absent on Core in 21 thin-seed and 42 later openings. Damage fields 134–135 differed on 91 openings and base health field 163 on 96. Early hits also changed current health on some later draws, including a rage change on draw 48. These different starting snapshots are recorded independently of the verdict. None of these 97 judgments relied solely on a missing fixture row.

There was no blanket skill maximization. The reference [level command](https://github.com/vmangos/core/blob/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/game/Commands/CharacterCommands.cpp#L1849-L1856) calls GiveLevel. [UpdateSkillsForLevel](https://github.com/vmangos/core/blob/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/game/Objects/Player.cpp#L5445-L5493) checks the always-maximize flag. On draw 48 the seeded skill-availability flags for Arms 26, Generic 183 and Human racial 754 are 1040, 1170 and 1170. Each includes bit 16. The [Core grant and cap logic](https://github.com/LyraCoreProject/LyraCore/blob/1263a9aefff4a01265a23b80bc06f78b8675cebc/module/src/skill.rs#L592-L771) covers selected tabs and combat lines. Arms had 1/1 on Core and 300/300 on the reference, while 183 and 754 were absent. A profession step word can differ after the paired debug grants even with the required current and maximum values. Such a step difference alone does not decide a score.

Draw 48 had one Great Rage Potion (5633) in backpack slot 25 in both references and on Core, unchanged before use. The SQL contained 5633, its spell 6613 and effect row 26452. The first run marked 274 unexpected and discarded its body. A diagnostic on the frozen build with the same requests and seed declared that opcode in the gain-rage checkpoint. It returned 10 for the same potion GUID, [never usable](https://github.com/vmangos/core/blob/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/game/Objects/ItemDefines.h#L50). That diagnostic supplies the reason byte only.

Draw 80 requires Rip ticks. Both attempts on 1813 reported immunity (7), consistent with its bleed immunity bit 16384. The initial comparison cannot measure that lifecycle. A replacement target 8596 survived the hit but killed the player during observation (701). Both recordings on 5286 and the scored replay reached six ticks. A preliminary replay missing the Cat Form display row was excluded and retained. The original reports and intermediate rejected recording are retained. Draws 70 and 86 also encountered immunity on 1813, an elemental with [disease and poison immunity](https://github.com/vmangos/core/blob/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/game/Objects/Creature.cpp#L436-L440). Their failures concern the response target and the cast duration respectively. Neither establishes a successful aura lifecycle.

The [combined-build diagnostic](diagnostic/README.md) is separate from both frozen scores.

## Dependency audit after scoring

**No frozen verdict depends solely on a missing drop pool or child spell. No exception or frozen rerun is required.** The [audit by draw](packs/dependencies.tsv) covers every recorded draw. It uses the available SQL packs identified in the table. The [cinematic review](spells/cinematic.tsv) supersedes the original timing notes.

For spells 3, 6, 15 and 79 the seated refusal precedes loot. Draws 30 and 31 lack destination flags on the totem cast independently of the later Lightning Shield 26364. Draw 35 differs in starting bag layout, 45 accepts Judgement without a seal before 20282 could trigger, and 48 refuses the potion. Draw 51 still enters combat late. Draws 66, 70, 81 and 83 omit the creature's explicit unit target. Draw 80 differs on Cat Form attack power and 86 on Serpent Sting duration. Draw 99 identifies the wrong casting item before any loot choice. On 59, both sides execute Maul at the swing, but Core omits its earlier 305. The missing Enrage child 25503 modifies armor, not the queued attack's start message. No result uses that armor difference.

Login visual 836 (ChrRaces loginSpellId) does not decide any scored action. The Blood Fury children were not invoked. Among creatures, 86 fail on death stops before loot, 12 on admitting an attack against a nonattackable target, one on the flight wait (2), and one on the fear refusal (92). Daze 1604 is a slow. Core's own fear 7399 is active at the finisher on 92 and independently requires refusal 30 instead of 100. Removing the shared 501 leaves all four groups intact.
