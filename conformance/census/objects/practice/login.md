# Object practice with login included

The frozen second sample scored **12/100 on actions only**. Its original comparison skipped the opening stream before the first action. The original score stays frozen.

The table holds the action verdict fixed and adds the [shared login comparison](../../compare_sample.py) to the same recordings. It counts completed practice replays. Sample 2 on COMBINED30 covered only earlier differences and timing holds.

| Build | Sample | Replayed | Action passes | Passes including login |
|---|---|---:|---:|---:|
| COMBINED29 | 1 | 82 | 66 | 0 |
| COMBINED29 | 2 | 88 | 30 | 0 |
| COMBINED30 | 2 subset | 58 | 9 | 2 |

On COMBINED29 the reference and candidate differed in the number of proficiency packets and the order of zone messages. Sample 1 also lacked creation spell data in the fixture. These counts measure agreement, including setup differences. They do not establish a Core cause for each miss.

The comparison uses each recipient's first CREATE and settled state. It checks player fields, inventory slots, skill triples by skill ID, the spellbook, cooldown membership, fixture targets and the order of 295, 103, 107, 150, 706 and 756. Creature path differences require separate navigation review. Extra ambient subjects outside the declared fixture set do not determine an object verdict.
