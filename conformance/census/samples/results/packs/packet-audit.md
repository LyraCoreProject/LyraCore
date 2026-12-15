# Original sample 1 packet self-check

This is a calibration of the [draft](sample-2-draft.md). No sample 1 verdict changes. Both populations exceed the proposed limit of five unresolved. These counts refer only to implemented predicates.

| Original reference pairs | Clear | Rejected | Unresolved |
|---|---:|---:|---:|
| Creatures | 63 | 0 | 37 |
| Spells | 91 | 0 | 7 |

Run `python3 packet_audit.py INPUT_DIR CREATURE_CASES_TSV WORLD_SQLITE OUTPUT_TSV` on the private inputs described in [calibration](sample-2-draft.md#sample-1-calibration-no-rescoring). [Each pair](packet-audit.tsv) includes the issues on each side. The last column counts returned timing checks and evidence gaps across the two runs. Clear requires the same observable invariants and no rejected or unresolved evaluated branch. Unimplemented checks are outside this count.

* The first creature pass was 55 clear and 45 unresolved. Of those 45, 30 lacked an anchor in at least one run and nine more had an untimed opening. Two of these, 48 and 98, admit an immediate opening cast when the duration reconstruction includes the same 100 ms observation tolerance. The remaining 37 have no defensible initial deadline. Twenty-two pairs show a timed first cast after an already engaged opening in both runs, seven have two untimed starts and eight lack an anchor or have mixed evidence.
* Spells 30 and 31 initially self-rejected. The target's first visible 316 came after its first 17052 and melee swing. The opening already sets combat bit 0x80000 in field 46. Both runs now validate repeat intervals while leaving the initial timer unresolved. Spells 45, 48, 59 and 79 also lack complete timing evidence. Spell 48 additionally has an unexplained delay and 32 needs a party.
* The initial six other creature discrepancies all admit legal schedules. This is separate from the unresolved opening group.

| Draws | Source and timing explanation |
|---|---|
| 35, 45, 78 | The three-second cast itself occupies the slot beyond its two-second repeat. CreatureAI.cpp:128–145 leaves the slot ready through a non-melee cast. Starts about 3.6 seconds apart are legal. On 35 and 45 the additional injured-friendly slot has no eligible target. Health stays above half before the finisher. ScriptMgr.cpp:2912–2916 and Unit.cpp:9570–9584 require more than 50% missing by default. |
| 40 | Two 9532 slots have mutually exclusive flags 0x40 and 0x80 (ScriptCommands.h:396–397). The stationary close fixture and melee swings permit the melee slot's 2–10 second repeat. A single observed cast cannot consume both slots. |
| 60 | Prior casts occupy the ranged slot. After 13578, Rain of Fire 11990 starts at about 10.9 seconds. Its channeled attribute and SpellDuration.dbc row 105 allow a 9-second channel beyond the 18-second observation. |
| 88 | Besides the caster's own occupancy, 6728 requires target 5, a non-top threat (ScriptCommands.h:1149). The solo fixture has only the top threat. |

## Quantities

[amounts.py](amounts.py) checked 279 creature-case damage logs, 29 spell-case damage logs and 15 heals. It left 30 and 7 special logs respectively outside the implemented formulas. It derives the discrete roll set from capped level, spell level, base points, level slope and dice (SpellCaster.cpp:1154–1225). Creature scaling uses class 1 melee power at both levels where attribute 0x80000 applies. Include Flame Buffet stacks on the hit and the Curse of the Shadowhorn coefficient (Unit.cpp:5175–5209 and SpellCaster.cpp:1680–1771). Recombine damage with logged blocks, resists and absorbs. This checks the pre-mitigation amount without certifying that the mitigation itself was legal.

Crit bonuses use integer halves for magic. Ordinary NPC spells cannot crit (Unit.cpp:5214–5221). Fractional health amounts can round either way (Spell.cpp:1297, SpellCaster.cpp:1289, Random.cpp:80–88). The upper legal heal for 8004 here is 195, since 194.5 can round up. [calibration.py](calibration.py) computes solo outdoor XP from player and victim levels, gray cutoff, zero-difference divisor, rank and template multiplier with single-precision rounding (Formulas.h:36–44,59–98,134–145). Absence is checked independently by the death sequence.

All eight controls in [timer_trial.py](timer_trial.py) rejected. They change a refusal, ability, XP, damage or healing, omit a guaranteed drop, cast too early or miss a guaranteed ability with open gates. For healing, 196 is outside the source range. The hidden-gate control remains unchecked. No roll rates were assessed.
