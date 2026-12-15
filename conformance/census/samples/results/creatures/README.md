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

## Reference repeat audit

The [100 original reference pairs](repeats.tsv) were checked again using only the saved captures and the recorder comparator. **All 88 combat pairs had rule differences. All 12 observation pairs were comparator clean.** No pair had a data difference in the comparator's separate classification. Zero data differences does not establish equal gameplay. The following counts overlap and do not assign new verdicts.

| Changed between first and repeat | Draws |
| --- | ---: |
| Loot entry, count, property or slot order, excluding money | 71 |
| Incoming swing sequence by spell, victim state or hit flags, excluding damage amount | 59 |
| XP packet amounts or presence | 41 |
| Combat event order or count across incoming swings, non-player spell goes and player cast results | 35 |
| Non-player 306 list, including opening and summoned actors | 12 |
| Set of non-player 306 spell IDs | 3 |
| Player cast result, spell, reason or checkpoint | 1 |
| Ordered death and kill credit opcodes | 0 |

The 12 changed 306 lists are 3, 9, 16, 23, 38, 39, 40, 44, 59, 86, 87 and 92. Only 38, 44 and 86 use different spell sets. On 23 the first pressure cast succeeds before 6982. The repeat receives 6982 during aggro and refuses pressure with reason 100. The other 23 of 35 combat-order changes keep the same 306 list. The TSV flags are 1 for different and 0 for same. The level flag compares the opening level field. The root flag compares checkpoint and opcode for root and unroot. These are screens, not proof that each differing roll is legal.

### Draw 94 with the corrected client

The [movement proof](../packs/opening.md) is a separate diagnostic reference pair. The frozen pair had 72 differences. The corrected pair has 63 (49 exact-field checks, six extra packets, seven missing packets and one list shape). Both corrected fights deliver 3148 then 6533, both root and unroot the player, both kill with 18761, and both award 236 XP. The first pressure cast 11659 succeeds at +4537 ms before 3148 goes at +4737 ms. The repeat has 3148 at +2715 ms before 11659 succeeds at +3718 ms. The root clears during loot in the first and during death in the repeat. Both fights contain eight swing packets. Money is 257 and 171, within entry 781's range 78–388. The first also gives one 2728, an optional 0.9675% row in creature_loot_template 781. The repeat gives no item.

[Matches in effect, rates checked separately](../../RULES.md#matches-in-effect-rates-checked-separately) requires each realized path to satisfy its own eligibility, timers, targets, order and consequences. List 7810 allows initial delays of 5–7 seconds and 1–10 seconds for 3148 and 6533 respectively. The exact engagement time before the opening is unknown. The pressure timestamps alone cannot verify either timer. The rule does not allow ignoring all 63 differences or choosing whichever reference matches Core. An unproved alternative stays unresolved. A deterministic violation that is independent of the differing roll still decides a mismatch. Both original references require a dead attacker stop on 94, and frozen Core fails it. No frozen mismatch relies on selecting a favorable outcome from two different branches.

For sample 2, freeze the branch decision before drawing. Record both realized paths, identify independent invariants, and require evidence for each allowed alternative. Compare a replay against the consequences of its own legal rolls, without swapping the first reference. If the branch cannot be verified and no independent violation decides the draw, report unresolved. Report rate coverage separately.
