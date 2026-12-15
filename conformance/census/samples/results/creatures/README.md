# Creature comparisons in progress
**All 21 preliminary creature comparisons are withdrawn pending replay.** See the [setup correction](../setup-messages.md).

[Both verdicts by draw](scores.tsv) use the [same frozen rules and dated amendments](../../RULES.md). Draws 1 and 2 were inspected before introducing the second score. The [pilot notes](../creature-pilots.md) document the first three decisions. Missing rows are pending.

The shared finisher defect is a missing SMSG_PARTYKILLLOG (501). After 18761, vMaNGOS [sends the player the kill credit](https://github.com/vmangos/core/blob/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/game/Objects/Unit.cpp#L1082). Exclude only that packet in the second score. The separate attack-stop defect affects the stopping attacker's own death flag, message count and direction. See [Unit.cpp](https://github.com/vmangos/core/blob/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/game/Objects/Unit.cpp#L2341-L2348).

[Input and report hashes](evidence.tsv) identify the first comparison. The [difference ledger](differences.tsv) includes every comparator discrepancy, including unpaired rolls, batching and downstream effects. The [review](review.tsv) gives counts and the strict decision. The [opcode sequences](order.tsv) show changed order for later draws. Pilot order is documented separately. A raw discrepancy alone does not establish an additional gameplay defect. For example, different creature levels can change XP, and empty loot on Core can leave the release step with no reply.
