# GameObject sample 1 dependency audit

**No omission found by this traversal could decide a frozen verdict on its own.** The [82 saved comparison packs](dependency-audit.tsv) contain 12 direct GameObject drops across eight draws. Their item entries, counts, chances, groups and conditions match the importer. No reachable item required a random property pool, weight, property or enchantment. The five blocked captures had no completed comparison to audit.

| Draws | Missing from scenario SQL | Effect on the first comparison |
| --- | --- | --- |
| All 82 | Login visual 836 and effect 3344 | Core sends the login visual directly in `module/src/native/world.rs:594–598` at `982657f51`. |
| 23, Egg-O-Matic 142071 | Item 8647 contains four possible drops, 8643–8646. The pack lacked all four nested loot rows and templates. | The action ended with accepting 2741. The player never opened 8647. |
| 31, Silithyst Geyser 181598 | Spell 29518 triggers 29519, which triggers 30176. The pack lacked both children, four effects and the area restriction on 29519. | Open Lock already sent mask 0 instead of 2048 on 305 before the child cast. See `module/src/spell/cast/scripted_effect.rs:1052–1054` and the [later control](diagnostic-bc966a53a.md). |

The traversal used [shared tools 8ef0ada06](https://github.com/LyraCoreProject/LyraCore/blob/8ef0ada06f9a75c75dbc4b532f94111e0a4403db/conformance/census/samples/results/packs/README.md) plus the scripted 29518 edge. We checked each retained reference and first report against the SHA-256 hashes in [final.tsv](final.tsv). The SQL hashes identify the saved diagnostic inputs on `bc966a53a`. The original recorder retained one checked trace per case. Separate repeats and a complete importer export for the scored `982657f51` were unavailable. The indexed `bc966a53a` export and the older spell and creature export gave identical missing-key lists. This audit cannot establish every column or the original database contents.

For the next diagnostic, point `CENSUS_PLAN` at the shared export for the selected Core commit. The default is the matching directory under `census2/diagnostic/<commit>/exporter`. Staging checks its revision, expands dependencies and writes a check per pack. It reports missing importer rows in `importer-gaps.json`. The disposable test reads the keys back before login and the summary requires the returned counts. Local staging verified all 82 check files. Database readback awaits the next combined build.
