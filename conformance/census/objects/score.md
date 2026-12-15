# Object comparisons on 982657f51

The [first comparisons](results.tsv) cover 81 of 100 draws. **6 passed and 75 differed.** The confirmed pass share is 6% (95% Wilson interval 2.8–12.5%). With 19 verdicts unresolved, the possible share ranges from 6% to 25%. Among completed comparisons, 6/81 passed (7.4%). The completed cases overrepresent chairs. The interval describes a binomial approximation for the observed share. It does not correct for the requirement to cover every recipe.

| Recipe | Pass | Mismatch | Ineligible | Setup blocked | Recorded, pending | Unrecorded |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| button | 1 | 1 | 0 | 0 | 2 | 1 |
| chair | 0 | 57 | 0 | 0 | 0 | 0 |
| chest | 0 | 6 | 0 | 0 | 0 | 1 |
| door | 2 | 1 | 0 | 0 | 0 | 0 |
| fishing | 0 | 0 | 0 | 1 | 0 | 0 |
| flag | 0 | 0 | 0 | 1 | 0 | 0 |
| goober | 0 | 3 | 0 | 0 | 2 | 0 |
| herb | 0 | 2 | 0 | 0 | 0 | 0 |
| mailbox | 1 | 0 | 0 | 0 | 0 | 0 |
| ore | 0 | 1 | 0 | 0 | 0 | 0 |
| questgiver | 1 | 2 | 1 | 0 | 0 | 4 |
| spellcaster | 0 | 0 | 0 | 1 | 0 | 0 |
| stone | 1 | 0 | 0 | 0 | 0 | 0 |
| trap | 0 | 2 | 2 | 3 | 0 | 0 |
| **Total** | 6 | 75 | 3 | 6 | 4 | 6 |

No pass depends on an unchecked random rate. Pending includes reports whose fixture or interpretation still needs review. The three hashes in each row identify the scenario, verified reference and Core report. A dash means the artifact is absent. The [bindings](bindings.md) describe private driver changes.

## Confirmed differences

- All 57 chairs sent teleport 199 before stand state 669. The reference sent 669 first. [Core seats the player after the leap](https://github.com/LyraCoreProject/LyraCore/blob/982657f51b653dde65bbcadd2e6c515fc645ffd7/module/src/gameobject.rs#L3401-L3406). The order alone fails each case. [The source review](review.md) separates the cinematic setup issue and covers the schematic, badge and both fissures.
- On 104569, 334, 161527, 157820, 181598, 13891, 17188, 164781, 3726, 1733 and 178245, [Open Lock](https://github.com/LyraCoreProject/LyraCore/blob/982657f51b653dde65bbcadd2e6c515fc645ffd7/module/src/native/cast.rs#L608-L624) sent target mask 0 in 305 and 306 and hit the caster. The reference used mask 2048 and the object GUID. Nine of these spells also lost their cast time. Item casts on 85563 and 6907 produced the same target difference. This affects 13 draws.
- On button 175788, field 9 was 1 instead of 33. The reference sets NO_DESPAWN on load in GameObject.cpp at lines 990–995 for this permanent object. Core starts from the template flags in module/src/native/object.rs at line 123 and adds the in-use bit at line 184. Entry 179558 showed the same missing bit in the fixture. Its original spawn has a negative delay, so the count excludes it pending a script check.
