# C39 disclosed swing exposure

Each row in [the table](swings-c39.tsv) groups one receiver's opcode 330 white swings by anonymous case, indexed run, attacker and **pre-strike** player Defense. The same case can have several rows when the skill advances. Gaps are per hand in ms, including across groups. A dash marks the first swing. No player white swing occurred in either direction's scan. All NPC attacks used the main hand against a standing target. The virtual weapon display is field 37. NPC skill is five times attacker level (SpellCaster.h 286). Defense is line 95 in the live player skill words. Count a critical once per packet when hit_info has bit 0x80.

Summed over attacks, vMaNGOS had 12474 attacker levels and 1117 Defense points. C39 had 13636 levels and 1295 Defense points. The staging roll used the minimum creature level on C39.

| Attacker minus victim level | Reference crits / attempts | C39 crits / attempts |
|---|---:|---:|
| −3 | 22/265 | 65/469 |
| −2 | 14/161 | 0/0 |
| −1 | 2/17 | 7/17 |
| 0 | 1/4 | 0/0 |

The preceding event is the last observed NPC cast start, reaction or movement since the previous swing. Steady indicates no such event. The mean excess over the per-actor attack period for steady intervals was 12.9 ms across 308 reference gaps and 11.6 ms across 344 C39 gaps. For intervals with a cast start it was 1388.8 ms across 40 reference gaps and 102.2 ms across 45 C39 gaps. Only one subsequent gap had movement as the last event. This split cannot determine the facing or range at an unobserved failed attack attempt.

### Pre-swing and cast audit

All 447 reference and 486 Core attempts had a standing target, Defense
line 95 and a zero skill bonus word before the swing. No visible aura
contributed attacker crit (52), incoming melee crit (187) or skill 95
(30 or 98). The fixture and pack generator did not script swing rolls.
These counts remain separate from the fresh-run decision.

For this second split, classify an interval by whether any NPC 305 occurred,
then bind its successful 306 by caster and spell. The one interval with a
movement update and no 305 is included in the first row. Means are excess
milliseconds over the current hand period.

| Intervening cast | Reference gaps | Mean excess | Core gaps | Mean excess |
|---|---:|---:|---:|---:|
| No 305 | 309 | 12.9 | 344 | 11.6 |
| Reset predicate true | 12 | 2399.4 | 12 | 383.3 |
| Reset predicate false | 28 | 955.6 | 33 | 0.0 |

The reset predicate uses Spell.h 302 and Spell.cpp 3805–3810 at d9173eca.
Among the last row, 13 reference casts and zero Core casts straddled the
hand deadline. None was channeled or had a white swing between START and GO.
The persistent extra period involved 3150, 3427, 3604, 5337, 6016 and 12166.
All six have attribute 0x400. SpellEntry.h IsNextMeleeSwingSpell, Spell.cpp
4104 and Unit.cpp 2250 queue them for the main hand. This is independent of
resetting the timer on an ordinary spell launch.
