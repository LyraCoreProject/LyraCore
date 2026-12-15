# Object comparisons on 982657f51

The [first comparisons](results.tsv) cover 69 of 100 draws. **5 passed and 64 differed.** The confirmed pass share is 5% (95% Wilson interval 2.2–11.2%). With 31 verdicts unresolved, the possible share ranges from 5% to 36%. Among completed comparisons, 5/69 passed (7.2%). The completed cases overrepresent chairs. The interval describes a binomial approximation for the observed share. It does not correct for the requirement to cover every recipe.

| Recipe | Pass | Mismatch | Ineligible | Setup blocked | Recorded, pending | Unrecorded |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| button | 1 | 1 | 0 | 0 | 2 | 1 |
| chair | 0 | 57 | 0 | 0 | 0 | 0 |
| chest | 0 | 4 | 0 | 0 | 1 | 2 |
| door | 2 | 1 | 0 | 0 | 0 | 0 |
| fishing | 0 | 0 | 0 | 1 | 0 | 0 |
| flag | 0 | 0 | 0 | 1 | 0 | 0 |
| goober | 0 | 1 | 0 | 0 | 2 | 2 |
| herb | 0 | 0 | 0 | 0 | 2 | 0 |
| mailbox | 1 | 0 | 0 | 0 | 0 | 0 |
| ore | 0 | 0 | 0 | 0 | 1 | 0 |
| questgiver | 0 | 0 | 0 | 0 | 3 | 5 |
| spellcaster | 0 | 0 | 0 | 1 | 0 | 0 |
| stone | 1 | 0 | 0 | 0 | 0 | 0 |
| trap | 0 | 0 | 0 | 7 | 0 | 0 |
| **Total** | 5 | 64 | 0 | 10 | 11 | 10 |

No pass depends on an unchecked random rate. Pending includes reports whose fixture or interpretation still needs review. The three hashes in each row identify the scenario, verified reference and Core report. A dash means the artifact is absent. The [bindings](bindings.md) describe private driver changes.

## Confirmed differences

- All 57 chairs sent teleport 199 before stand state 669. The reference sent 669 first. [Core seats the player after the leap](https://github.com/LyraCoreProject/LyraCore/blob/982657f51b653dde65bbcadd2e6c515fc645ffd7/module/src/gameobject.rs#L3401-L3406). The order alone fails each case.
- On 104569, 334, 161527, 157820 and 181598, [Open Lock](https://github.com/LyraCoreProject/LyraCore/blob/982657f51b653dde65bbcadd2e6c515fc645ffd7/module/src/native/cast.rs#L608-L624) sent target mask 0 in 305 and 306 and hit the caster. The reference used mask 2048 and the object GUID. Spell 22810 also lost its 5000 ms duration in the first three cases. Key item 6783 on 85563 produced the same target difference via the item cast path.
- On button 175788, field 9 was 1 instead of 33. The reference sets NO_DESPAWN on load in GameObject.cpp at lines 990–995 for this permanent object. Core starts from the template flags in module/src/native/object.rs at line 123 and adds the in-use bit at line 184. Entry 179558 showed the same missing bit in the fixture. Its original spawn has a negative delay, so the count excludes it pending a script check.
