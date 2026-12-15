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
