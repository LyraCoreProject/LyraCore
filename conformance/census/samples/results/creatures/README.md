# First valid replay of 100 creatures

Frozen Core `1263a9aefff4a01265a23b80bc06f78b8675cebc` against vMaNGOS `d9173eca3ea08dd985c52dabbcc826898d1d0b77`. [Causes by draw count](causes.tsv) overlap. The scores below use the same first valid comparisons.

| Score | Pass | Confirmed mismatch | Setup failure | Unrecorded | Other unresolved | Passes with unchecked rates |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Strict | 0 | 100 | 0 | 0 | 0 | 0 |
| Excluding only finisher 501 | 0 | 100 | 0 | 0 | 0 | 0 |

Both scores are 0/100 over the whole sample and 0/100 over completed comparisons. Each 95% Wilson interval is 0.0–3.7%. Identification bounds are [0%, 0%]. No pass depends on an unchecked roll. The sample weights entries equally. It does not measure ordinary gameplay frequency.

Of the 88 combat draws, 87 reach the finisher kill on Core. All 87 omit 501. Of those, 86 independently fail on 324. The [attack-stop fix f6b9dfe81](https://github.com/LyraCoreProject/LyraCore/commit/f6b9dfe8178910e5d5b8d61b3e36fca9275d0f39) is included in the diagnostic build. All 15 diagnostic cases with stops agree and draw 2 has no stops on either side. The fix is verified on that subset. The frozen score stands.

* Draw 2 independently fails the [flight wait](../creature-pilots.md#squirrel-flight). Draw 6 also enters combat early, as shown in the [opening audit](opening.md).
* Draw 92 has a different legal ability schedule. Both reference pressure casts are interrupted by 7399 at 1789 and 1796 ms. Core repeats 7399 after 12 s, inside the 10–14 s interval of slot 2. Field 79 contains 7399 from pressure +13800 ms into loot. On that branch, the finisher fails with 304 reason 100 (stunned) instead of 30 (fleeing). See [Spell.cpp](https://github.com/vmangos/core/blob/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/game/Spells/Spell.cpp#L6607-L6613) and [the frozen refusal](https://github.com/LyraCoreProject/LyraCore/blob/1263a9aefff4a01265a23b80bc06f78b8675cebc/module/src/spell/cast/resolve.rs#L3805-L3812). The differing roll and absence of kill credit do not decide this draw.
* Twelve weaker observation cases use the unmodified NPC after both factions failed to attack. Draws 10, 13, 18, 25, 27, 54, 61, 68, 72, 75, 79 and 100 all fail when Core admits the refused attack.

On draw 64 both references first show 1163 current and maximum health, then 31163 for both before incoming hits reduce current health to 30781 and 30871. The fixture checks the health update itself rather than requiring equal damage rolls. Draw 78 required the frozen importer output for summoned creature 10928 before its first comparison.

The [corrected comparisons](cinematic.tsv) replace all 21 preliminary rows. Each uses the original recording pair and the [shared cinematic completion step](../setup-messages.md). All 21 still fail both scores. Draw 17 also completed the opening health check and fails both scores.

[Both verdicts by draw](scores.tsv) use the [same frozen rules and dated amendments](../../RULES.md). Draws 1 and 2 were inspected before introducing the second score. The [pilot notes](../creature-pilots.md) document the first three decisions.

The shared finisher defect is a missing SMSG_PARTYKILLLOG (501). After 18761, vMaNGOS [sends the player the kill credit](https://github.com/vmangos/core/blob/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/game/Objects/Unit.cpp#L1082). Exclude only that packet in the second score. The separate attack-stop defect affects the stopping attacker's own death flag, message count and direction. See [Unit.cpp](https://github.com/vmangos/core/blob/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/game/Objects/Unit.cpp#L2341-L2348).

[Input and report hashes](evidence.tsv) identify the first valid comparison. The [difference ledger](differences.tsv) includes every comparator discrepancy, including unpaired rolls, batching and downstream effects. The [review](review.tsv) gives counts and the strict decision. The [opcode sequences](order.tsv) show changed order for later draws. Pilot order is documented separately. A raw discrepancy alone does not establish an additional gameplay defect. For example, different creature levels can change XP, and empty loot on Core can leave the release step with no reply.

The [opening audit](opening.md) corrects the earlier missing-cast claims. All seven investigated abilities appear when opening events are included.

For nonattackable creatures, both reference factions reject the harmful spell. The observation rows report the final faction's two recordings, creature create fields, 221 movement during the eight-second window, gossip response and attack refusal. The rejection is enforced by [Spell.cpp](https://github.com/vmangos/core/blob/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/game/Spells/Spell.cpp#L5604-L5611) and [Object.cpp](https://github.com/vmangos/core/blob/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/game/Objects/Object.cpp#L3745-L3790). When Core permits an attack, later movement and gossip can depend on that combat.
