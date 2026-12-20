# Diagnostic packs

These inputs are for a subsequent combined build. They never overwrite the sample 1 score or its first recordings. Use the [active mover protocol](opening.md) for new samples. The [dependency audit](dependencies.tsv) checks the 98 spell and 16 creature SQL packs from bc966a53a and the other 84 creatures' saved frozen packs. A missing pool marks a possible drop, even when the creature was never looted.

## Shared dependency and readback tools

Run the importer on the revision under test. Use the following calls in the recorder's Python seed builder with this directory on the Python import path. Table names omit the game_ prefix. The lookup must read the complete importer output for that revision and raise if the table or index is unavailable. An empty result means the importer emitted no matching row. Do not invent rows to satisfy a lookup.

```python
from dependencies import KEY, expand, write_check

def keep(table, row):
    staged.setdefault(table, {})[row[KEY[table]]] = row

drops = [row for table in ("item_loot", "gameobject_loot", "creature_loot")
         for row in staged.get(table, {}).values()]
gaps = expand(lookup, keep, spells=list(staged.get("spell", {})),
              items=list(staged.get("item_template", {})), loot=drops,
              references=[first_path, repeat_path])
write_check(input_dir / f"{scenario_id}.check",
            {table: rows.values() for table, rows in staged.items()})
```

Merge the returned rows with the ordinary fixture dependencies, including spells and templates from quest actions, creature AI, object scripts and item use. Keep the ordinary dependency walk for other kinds of effects. Run to closure if those paths discover new loot or spells. Report importer gaps separately and allow the replay. Serialize the merged rows, then insert [readback.inc](readback.inc) at the end of the disposable Rust seed function before login. The snippet expects `shard: &Standalone`, `scenario: &Scenario`, `core_root`, `PathBuf`, `anyhow::{Result, ensure}` and the CENSUS_CAPTURE output directory. It reads census-input/SCENARIO.check and writes SCENARIO.readback. If an expected primary key is absent, stop as a setup failure. This checks presence, not every column value.

## Audit findings

* 18 spell packs and 84 creature packs omitted possible drops' property pools. Spell 99 already included 301 loot rows for 5758 and every drop template. Of 251 entries in the guaranteed group, 136 need a property. The cached importer supplies 117 pools with 4,356 weight rows, 751 random properties and 391 linked enchantment rows (393 enchantment rows in the entire fixture). Neither “loot item” nor “invalid property pool” appears in the saved logs. The individual case log is empty, so that absence is inconclusive.
* Spell 45 lacked the child 20282 of 20289, including effect IDs 81128 and 81130. Spell 59 lacked the 5229 child 25503 and effect 102013. Spells 30 and 31 triggered Lightning Shield 26364, and creature 92 showed Daze 1604. The audit also found the login visual 836 throughout and unused Blood Fury children 23230 and 23234 in 15 packs. The traversal includes observed IDs as well as scripted, trigger and operand links.
* These are pack findings. The original diagnostic claims about Judgement damage, Enrage follow-up and empty random loot cannot establish Core defects without the corrected seeds. No comparison has yet used the new database readback.

## Running the next diagnostic

The [spell](spells.tsv) and [creature](creatures.tsv) manifests bind each recording recipe, first capture and repeat by SHA-256. Reconstruct the 198 TOMLs with `python3 unpack.py EMPTY_DIRECTORY`. The line dictionary in recipes.json stores repeated broadcast declarations once. Traces stay private. The 98 staged spells include the ineligible solo fixture 32 for diagnostic use only. No action for 14 or 24 is synthesized.

The next run begins with spell 63 alone. Check the Core mover body against its nonzero player GUID and require 226 at speed 14.0 and its 227 acknowledgement before releasing the other draws. Rows marked 618+ACK use the new opening on both sides. All other draws retain the original setup on both sides. The shared cinematic completion stays in both branches. Record the opening branch with each result.

Collect the opening separately, with zero-based index, opcode, recorded time and decoded fields, for the first reference, repeat and Core. [opening.py](opening.py) produces a compact event report for each side. Null opening times remain unknown. An opening cast counts toward the creature's behavior but cannot answer a later player request. Keep the full order and post-opening action comparisons separately.

**Changed diagnostic window for spell 23.** Extend only Core's final cast observation from 2,200 to 2,500 ms. Preserve the reference ending at 2,200 ms. All five +10 resource ticks were present in the old Core trace. The fifth came exactly at the cutoff, 149 and 133 ms after the reference ticks. Check whether a final 169 for the updated resource arrives in the extension. Report it separately from the common interval. This does not waive the timing difference.

## Controlled references

[Both captures per draw](controlled.tsv) cover four spells and fifteen creatures. All 38 recordings used mover selection and immediate acknowledgements. Seventeen pairs showed a player movement change on at least one side. Neither creature 9 nor 38 rolled one this time. No player 794 or 772 was observed. All four spells cleared the repeat comparator. Fourteen creature pairs require branch review. The two earlier sets (original and mover without acknowledgements) stay separate. The latter is superseded.

Creature 92 is a refusal diagnostic only. In both independent captures, fear 7399 recurred during pressure. The finisher returned 304 reason 30, loot returned type 0 and release was silent. Both were rejected by the death recipe. Keep those exact input digests. For a parser projection test the refusal and empty loot, retain the release request and inspect silence independently. Never report a kill, credit or XP comparison from this pair.

### Practice opening review

Before deciding a practice gate, run `python3 opening_review.py OUTPUT_DIR opening.tsv EXPECTED_COUNT` on each disclosed population's saved pre-action reports. Require one report per draw. Review even a clean action comparator for login differences. The tool groups each changed field or mechanism once per draw and stops for review above 20 of the full 100. A subset cannot establish the absence of other widespread findings in the last full table. Bind both references to the same actor and input, separate setup mistakes from product defects, and keep checking the action after each opening difference.

### Disclosed C39 spell field checks

[The amount check](amounts.py) binds Flash of Light 19993 to its preceding
player rank and target. SpellCaster.cpp 1154–1191 and SpellEffects.cpp
4485–4501 at d9173eca use the parent rank's level-scaled dice and stochastic
rounding, followed by the active libram bonus. An unbound child remains
unchecked. In both histories on both sides, all 12 observed heals across
the three amount-only leads were legal. For 19942 the two reference values
were 306 and 288, and Core produced 293 and 310.

[The supplementary decoder](wire_fields.py) reads retained server frames.
The 1.12 speed changes use a packed GUID, counter and float. Pushback and
visuals use a full GUID and one unsigned word. It consumed 175 pushbacks
(482), six visuals (499) and 35 each of 226, 228 and 230 on C39. For each
body the decoder rejected both a missing final byte and an extra byte.
A visual payload of `0200000000000000b6010000` identifies caster 2 and kit
438. Decoding alone does not establish field equality, timing, multiplicity
or a pass. The original strict comparison remains intact.

### Rank and spellbook preflight

Pass every login grant (including inactive spells), every staged spell and all
observed spell IDs to `dependencies.expand`. For each spell, load the exported
chain, follow its first, previous and prerequisite ranks, then follow the raw
book successor independently. Keep a visited set across both relations since
the previous and next ranks can form cycles. Only the original grants belong in
the character's spellbook. Verify the emitted definitions against the full
export before use and check loaded keys before the first action.

A read-only check of the disclosed C42 packs found all lower ranks and book
links for staged spells. Definitions reached by following the links were
missing in five of ten spell packs and five of twenty creature packs. Rebuilding
the packs against the same export covered all 1,689 and 4,579 spell definitions
respectively, counting a definition once per pack. That includes 374 and 700
login grants. The existing missing form 2 in the importer remains separate.
This was a pack check only. The frozen histories and their scores are unchanged.
