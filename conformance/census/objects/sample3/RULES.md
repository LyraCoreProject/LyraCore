# GameObject sample 3

The primary score covers 100 solo draws. Draw ten more entries from each of three separate populations for descriptive results. Keep their denominators separate. Keep all seeds, entries, cases, recordings and packs private. Samples 1 and 2 retain their original rules and scores.

## Frame before the draw

Start with all 4,064 distinct entries in the [patch 10 frame](../eligible.tsv) from vMaNGOS World database 464179081673cfd240f7ffe7f0daf96bca0b5a70 and client 5875. Apply these tests in order across the entire frame. Use all active spawns when deciding where an entry is available.

| Population | Entries | Test |
| --- | ---: | --- |
| Previous draws | 200 | All draws from the first two samples, including unresolved cases |
| Inactive lair scenery | 74 | Map 249 only, trap display 4392, 4472 or 4473 without radius, spell, battleground trigger, script, spell target or linked parent |
| Empty questgivers | 14 | No patch 10 offer, turn-in, gossip menu, script, spell target or linked parent |
| Battleground | 60 | Flag stands or spawns confined to maps 30, 489 and 529 |
| Party and instance | 1,082 | Party-only spellcasters or spawns confined to dungeons and raids |
| Other multiplayer | 47 | Mail exchange with a second character |
| Solo | 2,587 | All remaining entries, including joining a meeting stone queue alone |

The two scenery exclusions require evidence of no player-visible behaviour under default settings. GameObject.cpp 465–488 returns before a proximity trigger at zero radius unless cooldown equals three. The display animation in GameObject.cpp 1487–1501 needs a caller. The lair script declares two trap constants but never uses them. GameObject.cpp 1457–1470 uses the questgiver's script or prepared menu. Check spawn scripts, template script names, spell targets, linked parents, gossip and active quest relations before exclusion. Retain uncertain entries. A missing trigger, missing terrain, missing adapter or failed setup stays unresolved. Do not redraw.

## Selection and actions

Generate 32 private random bytes once and encode as lowercase hex. Within each population and recipe, rank by SHA-256 of seed, population, recipe and decimal entry separated by single tabs, UTF-8 without newline. Break ties by numeric entry. Allocate one draw per nonempty recipe per round in descending order of original population recipe size, then alphabetical order for ties. Skip exhausted recipes. Stop at the population quota. Use the [sample 2 actions](../sample2/RULES.md) for each recipe, including visible scripted consequences. Use the lowest active spawn GUID supporting the selected population and action, or the source summon for an unplaced spellcaster. Freeze the cases, ranks, source rows and legal branches before recording. Verify actual effects on both references. A query, spawn or refusal alone cannot pass.

## Comparison

Use the shared opening at 57a24b62d, including active mover and all forced movement acknowledgements. Use two independent reference sessions on manifest bb3105c97d676fcbf1bf494519c1ef3a55e4ae816da4ddc00304cb5a7bc48860. Save the manifest digest and scenario hash with the pair. Require matched geometry for movement on mapped land. Keep captures private on the test hosts. Missing coverage is unresolved.

Apply the [first replay rules](../RULES.md), [movement rules](../../movement.md) and [script order rules](../../script_order.md) frozen at 129446bec. Include the opening and all participants. Verify complete identity links, inventory, skill triples, charges, order, state, timers and persistence. Check each immediate reply at its first eligible update and each timer from its local causal anchor using the [timing controls](../timing/). Retain raw arrival differences. Check legal random branches and their consequences on each side from the pinned source rows. Unproved alternatives stay unresolved. Report unchecked rates, strict exact matches and passes depending on an allowed permutation separately.

Wait for the designated combined build. Verify the pack dependencies and readback before the first action. Only setup errors without a valid comparison can be corrected and retried. Keep the original evidence. Report each population and recipe separately with passed, different and unresolved counts, Wilson 95% intervals, lower and upper bounds over all draws, and the completed-comparison rate. The solo target is 93 of 100 including login. Unresolved cases count against that target.
