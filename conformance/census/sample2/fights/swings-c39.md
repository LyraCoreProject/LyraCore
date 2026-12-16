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
