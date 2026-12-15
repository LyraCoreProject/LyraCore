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
