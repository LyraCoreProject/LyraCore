# Object practice on 6f68db09e

These are disclosed replays. The original action-only scores remain 6/100 and 12/100. Both practice sets use Core 6f68db09ef70fd32311d83446c3424a1f4d3aed1 and the Argus Wasm with SHA-256 fad12d8631a61f1f6553e7a0977427e45175fcb5c0211584cefb1d0feaac22d2. The nine movement pairs used the same 123-tile manifest on both sides, 06a47c602de94c041662dd7a5f4703f14f1f4cd8de17c51256d26d809ac9c906.

| Sample | Scope | Pass | Different | Unresolved |
| --- | --- | ---: | ---: | ---: |
| 1 | Actions | 80 | 2 | 18 |
| 1 | Including login | 80 | 2 | 18 |
| 2 | Actions | 72 | 11 | 17 |
| 2 | Including login | 72 | 11 | 17 |

No pass needed a script tie. Seven fishing logins showed field 46 at 4104 on the reference and 8 on Core. Five had an independent equipment difference. Two lacked two verified pool catches and remain unresolved. The live inventory check compares the same starting slots before testing update order. Changing the candidate to the reference removes the equipment finding. Nine level-one setups saved 80 energy before login, which filled to 100 during login. The first assertion failures remain on file.

## Differences by first independent cause

| Sample | Cause | Owner | Cases |
| --- | --- | --- | ---: |
| 1 | Quest credit and object updates split across packets | Quest | 2 |
| 2 | Equipping a two-handed item duplicated item creation and split owner fields | Quest | 6 |
| 2 | Damage left health inconsistent with the projection | Spells | 2 |
| 2 | Button state preceded item consumption | Quest | 1 |
| 2 | Cannon animation after 3880 ms against 3609 and 3607 ms | Objects | 1 |
| 2 | Five nearby clients missed the flag carrier cast | Battlegrounds | 1 |

One equipment case also had a damage range difference and early quest credit. Both flag references showed the cast before chat and stand removal. The missing chat needs the battleground text rows in the pack. We counted only the independent missing cast. Removing any of the three adjacent packets failed the reference check.

## Unresolved cases

Sample 1 includes three ineligible entries, six without a verified trigger at replay time, two multiplayer setups and [seven disputed pairs](references.md). The subsequent reference checks do not add Core passes.

Sample 2 includes eight trigger or coverage cases, four portals without the origin map's transports, a guest transfer setup, two instance logins that sent the player home and two fishing pairs with one open-water catch. The instance logins left the player at the human start coordinates before the first action. We did not count the missing buttons as a gameplay difference.

After the replay, seven of fourteen trigger investigations produced a visible effect on the reference. Two entries are inactive scenery and five still require an encounter or event. The seven probes had gaps in terrain or movement coverage. Portable setups need the verified land pad. Native scripts and doors still need their source locations. Neither a trigger alone nor a missing navigation tile proves a Core difference.
