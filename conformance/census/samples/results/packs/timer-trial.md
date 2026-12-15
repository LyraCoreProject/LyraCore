# Sample 1 packet timing pilot

**Ten pairs cleared the pilot, zero unresolved on its checks.** These are the first five creature and first five spell draws, both original vMaNGOS runs of each. No Core comparison, server patches, new draw or change to sample 1. Run `python3 timer_trial.py INPUT_DIR CREATURE_CASES_TSV WORLD_SQLITE` with the same private inputs as [calibration](calibration.py).

Each pair had identical invariant sequences and neither run had a violation or an unchecked deadline. The [draft](sample-2-draft.md#packet-timing-on-both-sides) explains the source and scope of the clock. A feasible timing explanation suffices here. It does not recover the actual random numbers.

| Draw | Additional evidence |
|---|---|
| Creatures 1, 2, 4, 5 | No creature spell-list deadline on the bound fixtures. Checked the existing combat, XP and loot invariants and direct guaranteed loot. |
| Creature 3 | Neither run has a timed 316 or 323. Opening START of immediate slot 10452 and its GO 1,270 or 1,222 ms into aggro allow starts at −930 or −978 ms given 2,200 ms duration. Both fit inside the opening. Taking these as possible engagement times puts 10733 at 10,674 or 8,265 ms into combat, inside 7,600–14,400 ms. A competing 10733 overlaps the repeat window of 10452 in both runs. The ready slot can resume after that cast. |
| Spell 1 | Aura 20914 appears and clears after 300 seconds within tolerance. |
| Spell 2 | Noncritical heals of 193 and 181 both fit 170–195. |
| Spell 3 | Hit with positive damage versus miss reason 1 without damage. The target's 17052 is observed in one run. In the other the observation ends before the latest eligible start. No absence verdict is due. |
| Spell 4 | Dispel removes 3409. |
| Spell 5 | Effect 97 binds the newly created 15186. |

## Controls

All six were rejected. Mutating decoded packets changed a refusal reason, introduced spell 999999 and changed XP to 999999. The loot check rejected omission of 4656 from template 60, a source row outside the five creatures. For list 70370 slot 1 (100%, 9–13 s), the synthetic unobstructed interval accepted both endpoints, rejected 7,599 ms and rejected no cast through 14,401 ms. Removing evidence for any one gate changed the latter to unchecked.

The pilot leaves gate evidence unknown by default. None of the ten needed proof that a missing guaranteed cast was overdue. The missing-cast control tests the decision given complete evidence, not automated reconstruction of that evidence. The pilot uses the fixed checkpoint windows of these recipes. It checks the five specified spell effects and list slots, and does not yet certify all damage ranges, EventAI actions, packet layouts, drop group constraints or every intervening state. Zero unresolved here cannot predict the unresolved fraction for a fresh sample.
