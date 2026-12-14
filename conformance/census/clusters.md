# Ordinary quest transactions

**Ordinary quest transactions 41/104 passed (39.4%) across 103 distinct quests.** This is the measured subset on LyraCore `44b43e9626e72bf2bece91e9c30a428b23245635`. It does not estimate all gameplay.

| Stage | Count |
|---|---:|
| Patch 10 quest entries | 4433 |
| Ordinary candidates | 3286 |
| Raid or coordinated, separate and unmeasured | 308 |
| Elite, PvP or dungeon, awaiting group review | 839 |
| Generated collection cases | 318 |
| Generated ordinary delivery and choice cases | 122 |
| Rejected delivery recordings at the current scenario hash | 33 |
| Verified ordinary transactions | 104 |
| Replayed transactions | 104 |
| Failed replay setup | 0 |
| Distinct failing signatures | 10 |

A one-point standing difference passes only for fractional gains under the player’s level, Diplomacy and faction rate. Raw counts retain the difference. See vMaNGOS Player.cpp line 6351 for the rounding rule. A separate rate test must check probabilities.

Each completed accept, completion and reward sequence has one vote. Two choices for the same quest count as two transactions. The only scored activity is questing, with weight 100%. No player-frequency weights are available. Quest queries, controls, refused turn-ins and setup failures earn no credit and stay outside the measured fraction.

[Failures by signature](clusters.tsv) count affected scenarios once per rule, opcode and field path. A scenario may appear in several rows. Locations are investigation leads. [Verdicts](results.tsv) retain raw difference counts. [Trace hashes](traces.tsv) include unscored controls.
