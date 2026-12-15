# Ordinary quest transactions

**Ordinary quest transactions 137/137 passed (100.0%) across 136 distinct quests.** This is the measured subset on LyraCore `d3e85242d817d4b4c0ab3b40a77a4f37d758b545`. It does not estimate all gameplay.

Of 133 completed transactions in the [44b43e962 baseline](baseline/44b43e962/clusters.md), 133 have a verdict on the identical trace in this run. Passes on those traces went from 41 to 133. 92 changed from fail to pass and 0 from pass to fail.

| Stage | Count |
|---|---:|
| Patch 10 quest entries | 4433 |
| Ordinary candidates | 3286 |
| Raid or coordinated, separate and unmeasured | 308 |
| Elite, PvP or dungeon, awaiting group review | 839 |
| Generated collection cases | 318 |
| Generated ordinary delivery and choice cases | 122 |
| Rejected delivery recordings at the current scenario hash | 33 |
| Verified ordinary transactions | 209 |
| Replayed transactions | 137 |
| Failed replay setup | 0 |
| Distinct failing signatures | 0 |

A one-point standing difference passes only for fractional gains under the player’s level, Diplomacy and faction rate. Raw counts retain the difference. See vMaNGOS Player.cpp line 6351 for the rounding rule. A separate rate test must check probabilities.

Each completed accept, completion and reward sequence has one vote. Two choices for the same quest count as two transactions. The only scored activity is questing, with weight 100%. No player-frequency weights are available. Quest queries, controls, refused turn-ins and setup failures earn no credit and stay outside the measured fraction.

[Failures by signature](clusters.tsv) count affected scenarios once per rule, opcode and field path. A scenario may appear in several rows. Locations are investigation leads. [Verdicts](results.tsv) retain raw difference counts. [Trace hashes](traces.tsv) include unscored controls.
