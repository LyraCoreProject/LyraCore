# Creature pilot adjudication
**Withdrawn preliminary analysis.** See the [cinematic setup correction](setup-messages.md) and [current creature ledger](creatures/README.md).

All three pilots failed both [comparisons](../RULES.md#creature-reporting-amendment-after-pilots-1-and-2). Times below are milliseconds from the relevant checkpoint. These are diagnostic findings from the first three draws, without a sample rate.

## Shared finisher

After spell 18761, both captures of each pilot reported one SMSG_PARTYKILLLOG (501) with the player as killer and the same creature as the instakill victim. Core emitted none. vMaNGOS [builds the packet](https://github.com/vmangos/core/blob/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/game/Objects/Unit.cpp#L1020-L1024) and [sends it directly to the tap holder](https://github.com/vmangos/core/blob/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/game/Objects/Unit.cpp#L1082). This discrepancy counts only in the strict score.

## Attack stops

In SMSG_ATTACKSTOP (324), [Unit.cpp lines 2341–2348](https://github.com/vmangos/core/blob/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/game/Objects/Unit.cpp#L2341-L2348) sets `dead` from the stopping attacker's own health. Both reference directions occur at the same timestamp within each death checkpoint.

| Draw | First reference | Repeat | Core |
| --- | --- | --- | --- |
| 1 Plaguehound Runt | 61 ms | 151 ms | 0 and 100 ms |
| 3 Thaurissan Firewalker | 61 ms | 42 ms | 0 and 100 ms |

For each creature, the reference sends one creature → player stop with `dead=1` and one player → creature stop with `dead=0`. Core sets the creature's flag to 0, duplicates the creature → player stop and omits the reverse stop. For draw 3 the first usable replay includes creature spell list 70370. The earlier diagnostic lacked both AI slots.

## Squirrel flight

Draw 2 had no 324 packets in either reference or Core. Its independent mismatch is the interval between SMSG_MONSTER_MOVE (221) legs. The two reference pauses were 1110 and 1129 ms. Core started its second leg 5000 ms after launching a 4666 ms leg, leaving only 334 ms. Without a speed change, the [timer](https://github.com/vmangos/core/blob/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/game/Movement/FleeingMovementGenerator.cpp#L71-L73) and [movement update](https://github.com/vmangos/core/blob/d9173eca3ea08dd985c52dabbcc826898d1d0b77/src/game/Movement/FleeingMovementGenerator.cpp#L171-L173) require at least 800 ms after arrival. The loot error and absence of a release reply agree. The replay parser required a release opcode declaration, so that declaration alone contributes no evidence.
