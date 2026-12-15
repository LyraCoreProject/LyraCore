# First-comparison ledger

The [protocol](../RULES.md) and draw order are frozen at `234716fdd`. This ledger records adjudicated rows as they become available. Until the full table appears, missing rows are pending and the ledger has no rate denominator.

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
