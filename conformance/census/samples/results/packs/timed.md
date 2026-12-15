# Timed pull trial on sample 1

**10 clear, 0 rejected, 0 unresolved on the packet audit.** Two vMaNGOS traces per creature. All 1,652 packets had nondecreasing receive times, including the login burst. All 20 runs began with a visible, idle creature. Hostile 316 and the first matching 323 came together 19 times and 1 ms apart once. The wider fallback was unnecessary. None of these counts is a Core score. The strict repeat comparator did not establish any exact pair. Twenty-four direct damage records were checked and four special records lay outside the formulas.

[Inputs and results](timed.tsv) show offsets from the first timed request. The sample spans missing anchors on both runs (8, 11, 91, 94), untimed openings (7, 55, 67), mixed evidence (23, 26) and an opening paired with a delayed repeat (48). Choose by the initial audit before its delay corrections. Use [receive-clock.patch](receive-clock.patch) on the disposable single-character recorder after the movement installation. Opening offsets share the send clock. The initial recorder started the clock earlier in the same process, which cancels on subtracting send time. The patch explicitly resets at player login. The action offsets remain relative to the logged send. Preserve the clock lines privately with each trace. [pull_trial.py](pull_trial.py) reads SCENARIO.first and SCENARIO.repeat each with .toml, .json and .clock (ordered step-to-send-ms JSON), followed by the creature frame, reference SQLite file and output TSV.

## Changes before comparison

* Start at 27 yards. For 7, 8, 26, 55, 67 and 91 use the hostile cast as the first timed request. Draw 67 shows the 22.5-yard approach in opcode 221 taking 3,750 ms. Gouge's range index 2 requires reach and facing. A ready slot waits through the approach. See Spell.cpp:6878–6902, Object.cpp:1874–1889 and Unit.cpp:10374–10395.
* In 11, 23, 48 and 94 a stationary ranged creature produced loot error 4 (LootMgr.h:88, Player.cpp:7813–7816). Keep these invalid setups. Advance six yards once per second four times before the curse. Draw 23 wandered 4.5 yards off axis. Its first approach left the player more than five yards from the corpse, so add a final three-yard step to the original spawn point. Both subsequent pulls completed loot and release.
* In 11 and 94, Throw has a five-yard minimum after subtracting combat reaches. The final approach puts the remaining NPC path inside this minimum. Verify the straight spline endpoints or stop, the absence of a later exit and actual melee contact. The first throw before closing on 94 stays in the event sequence. See Object.h:572, Object.cpp:1633–1666, Spell.cpp:6931–6936 and CreatureAI.cpp:168–192.
* The old declarations rejected force root and unroot on 67 and 91 despite successful acknowledgements. Keep the first two captures with valid timing and transaction evidence, including the rejected packets. For 67 the declaration was repaired between captures. For 91 retrieve the retained first and its rejected repeat. Extra validation runs from the declaration repair are excluded from the pair by order. No comparison against Core and no frozen change.

## Forecast for the remaining 29 of the initial 39

The revised duration rule already cleared 98. Direct timed pulls should restore the initial clock for 9, 16, 17, 19, 20, 24, 31, 43, 44, 47, 49, 53, 56, 59, 62, 64, 66, 71, 82, 83, 89 and 92. Use a timed approach for ranged 14, 22 and 73. These are predictions about the clock alone. Control effects may still interrupt the transaction. In particular 92 can fear the finisher.

Three need more than a clock. Draw 12 needs facing evidence for Backstab, 15 needs a ranged Throw opportunity before closing, and hidden 33 requires evidence of reveal. No unseen initial timer can be classified from a later target switch.

## Timed spells

[Six of seven](timed-spells.tsv) now clear the original timing audit in both directions. Spell 32 remains unresolved. Its party-only use had empty target lists and needs a second player. The single-character clock cannot repair that. These are additional sample 1 trials, entirely separate from the frozen scores.

Spells 30 and 31 now show engagement before the first attack and before subsequent target changes. Timed pulls also bound 45 and 79. On 48, both captures show primary-target stun 20511 from Intimidating Shout 5246. The stun flag 0x40000 and slot 79 appear together, then clear at cast +7,946 and +7,990 ms. Spell 17052 sends GO at +8,042 and +8,188 ms. UnitDefines.h:509 and Spell.cpp:6607–6610 account for the wait.

On 59, the first approach crossed the attacker during its chase and the player faced away (326). Shorten the approach to two seven-yard steps. The first valid Maul then hit despite two earlier out-of-range swing errors (325). Preserve that run and the next in order. The old decoder rejected an empty body. Combat.cpp:20–22,65–67 establishes both are empty. The [decoder patch](swing-replies.patch) accepts each empty response without removing the event.
