# spell census

This census predates the vmangos port and cannot be regenerated: the importer no longer has a census mode.

vmangos commit: `464179081673cfd240f7ffe7f0daf96bca0b5a70`. Classic SHA-256: `d2083bcd2670451279cbf93af138eadae04c6d183a4cd0ff0357047e4a565de6`. SQLite SHA-256: `a8ce8ecc8e9c9d00dfe23321d0763cf8aee19677c836f1e1b9acc15fb1fbd5c9`.

Counts and keys come from production plans for patch 10 and build 5875, without applying them to a Realm.

| Module table | Classic | vmangos |
| --- | ---: | ---: |
| game_creature_ai_spell_metadata | 83 | 83 |
| game_spell | 22357 | 22381 |
| game_spell_effect | 27000 | 27033 |
| game_spell_reagent | 4439 | 4440 |

## game_creature_ai_spell_metadata

Entry key: `spell_id`. Counts above include all rows per entry.

Added (0): none.

Removed (0): none.

## game_spell

Entry key: `spell_id`. Counts above include all rows per entry.

Added (24): 14009, 17049, 18102, 20227, 20803, 21329, 21689, 21746, 21947, 21948, 23263, 23358, 23494, 23846, 23847, 24403, 24404, 25062, 25837, 4053, 7995, 7996, 8175, 8877.

Removed (0): none.

## game_spell_effect

Entry key: `spell_id`. Counts above include all rows per entry.

Added (24): 14009, 17049, 18102, 20227, 20803, 21329, 21689, 21746, 21947, 21948, 23263, 23358, 23494, 23846, 23847, 24403, 24404, 25062, 25837, 4053, 7995, 7996, 8175, 8877.

Removed (0): none.

## game_spell_reagent

Entry key: `spell_id`. Counts above include all rows per entry.

Added (1): 8877.

Removed (0): none.

## Differences

- The complete spell catalogue uses the selected vmangos spell_template rows in both profiles. The same derived rows supply the Base Snapshot. SpellCastTimes, SpellDuration, SpellRadius and SpellRange remain separate client tables.
- The detailed field comparison is in dbc-diff.md. Existing effect translation and synthetic fishing markers remain. Some source scripts remain unsupported. The 34 wide modifier masks reported below now use both words of `EffectItemType` on import and during play.

## Consumed floors

| Floor | Minimum | Classic | vmangos |
| --- | ---: | ---: | ---: |
| SPELL_TOTAL | 8000 | 22357 | 22381 |

## Compatibility Manifest

Historical production findings, with source keys omitted here. The import prints the full findings. The approved-value Source Profile gate is due in S6c.

```json
{
  "client_build": 5875,
  "family": "spell",
  "findings": [
    {
      "classification": "unsupported",
      "code": "spells.script",
      "occurrences": 286
    },
    {
      "classification": "unsupported",
      "code": "spells.modifier-high-mask",
      "occurrences": 34
    },
    {
      "classification": "unsupported",
      "code": "spells.custom-flags",
      "occurrences": 47
    }
  ],
  "format_version": 1,
  "patch": 10,
  "source": "vmangos"
}
```
