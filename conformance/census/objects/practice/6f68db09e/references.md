# Reference checks after disclosure

These checks leave the [first results](../../final.tsv) unchanged. New pairs use the 254-tile manifest `bb3105c97d676fcbf1bf494519c1ef3a55e4ae816da4ddc00304cb5a7bc48860`. The [original rules](../../RULES.md) require all the consequences of a legal roll. A successful reference check establishes eligibility for practice replay. Only a comparison can establish a pass.

## Seven disputed pairs from sample 1

| Entry | Result | Evidence |
| --- | --- | --- |
| 105581 | Reference pair verified | All 17 differences are item rolls in 352, the receipt in 358, or fields 3 and 14 on item creation and return. |
| 180529 and 180544 | Unresolved | Both summons use 24734. The random Templars are legal, but extra equipment updates, different speech or subsequent casts still need independent evidence. |
| 180539 | Unresolved | Only one valid fresh recording. The repeat failed the observation checks. |
| 180751 | Unresolved | One catch used the pool and the other used the bobber for open water. Both must use the drawn pool. |
| 180891 | Unresolved | The invitation cast 26373 in both sessions. Neither shows the required trap spell 26448. |
| 113529 | Unresolved | Both show 4170 and the animation. Only one shows reset 533 in the observation window. |

For 105581, World loot table 2284 has 155 independent entries and four equal-chance groups at patch 10. Each take selected exactly one entry per group. Both gave 242 coins. The first take put one 3827 in bag 255 slot 25, the second put two 6149 there. Both quantities, all other drop counts and both random properties (529 and 1206) match their source rows. The chosen item retained its owner, slot, GUID and quantity through login. In each trace the validator rejected a count of 99, a missing group, a wrong property and a wrong owner.

In vMaNGOS d9173eca, silithus.cpp 40–87 chooses a line and a creature separately. The two Templar pairs drew 15307 then 15211, and 15307 then 15212. The draw alone cannot justify ignoring the other packets. In arathi_highlands.cpp 454–464 the cannon trap's own use returns immediately. The player must operate the separate cannon.

## Trigger checks

A placed object binding uses the recipient's CREATE and both the template and low spawn GUID. Removing an object invalidates its binding. A summoned portal or bobber still requires its owner's GUID. The adapter rejects the wrong spawn, wrong entry, zero, overflow and a second recipient who did not see the object.

* For the lever at 32443, gameobject_scripts command 11 opens door 20835 for 15 seconds. Require a state change on that door and the lever.
* For the Onyxia head, quest_end_scripts 7496 starts generic_scripts 7496. Command 9 respawns 40135 after 12 seconds for two hours. A repeat that already sees the head at login fails the prerequisite.
* For the Stone of Binding, blasted_lands.cpp 29–48 calls spell 10834. Require the native binding, quest 2681 and servant 7669. For the Demon Portal require quest 5581, the item cast 18762 and its effect. An attack interrupted the second cast in the shared instance.
* Heigan's UpdateEruption in boss_heigan.cpp 228–252 calls Use with the plague wave as target, then sends a custom animation. The candle requires the ritual sequence in dreadsteed_ritual.cpp 262–293. Neither a detached prop nor a direct client use proves those encounters.
* GameObject.cpp 2168–2188 checks gameobject_requirement for a dead creature or active object. We require positive evidence of that prerequisite even if the server would skip an unloaded object. None of the thirteen disputed spawns has such a row.
* For a linked trap, GameObject.cpp 1284–1320 searches around the parent. Check pool membership before binding the chest. A zero-visual spell may require checking its spawned creature instead of assuming a visible spell packet.
* The Gnomeregan charge requires the instance controller (instance_gnomeregan.cpp 151–177). The necropolis requires an invasion and its relay chain. The visual object only sets activity and visibility (scourge_invasion.cpp 278–290).
