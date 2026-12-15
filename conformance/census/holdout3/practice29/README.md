# COMBINED29 disclosed quest practice

This reruns the 32 misses in the third sample. The frozen 68/100 score on COMBINED18 stands. The subset is selected on earlier failure, so it cannot estimate a new population score.

## Inputs

The server was f45cf8b526e8602d51b41b5406a81206b03a8ccf with fixture Wasm SHA-256 b795a93145c3bfbbc52032677db52db524e36ff7c51cb54ff056c3f7feef8fe5. Packs used the COMBINED26 full export. The COMBINED27 test driver and unchanged importer were reused for COMBINED29. The stopped World was built once with the same COMBINED29 Wasm. The full source load passed, shutdown returned status 0 and the bundle was 543,013,078 bytes. Each World attempt used a fresh copy.

Both modes replay the recorded actions against the original two references. Read P as pass, M as mismatch, U as unresolved and a dash as unattempted. A receipt alone does not settle the verdict. Pack classification includes all observed differences, even ones that the original score did not need to cite. The paired table records selected discrepancies. The evidence table hashes raw packet bodies, decoded capture, client requests and logs. A dash in an evidence column means no artifact was available.

## Opening correction

The initial practice shell enabled two movement flags but omitted CENSUS_HELD_OUT, the switch that actually enables 618 and the forced movement acknowledgements in this driver. The transport accepted a zero mover before quest input. The evidence table retains those attempts with an invalid prefix. They gave 14 passes, 16 mismatches and 2 unresolved in packs. The escort and trap failed before payment. After correction, both reach payment and still have independent mismatches. The reference and C18 sample captures already had 618.

The corrected driver requires a cleared mover override and one permit for the character before input. For every corrected capture, also verify that the first client packet is 618 with the exact opening GUID in eight little-endian bytes. The gameplay binary, packs, reference pair and snapshot are unchanged.

## Checks on the pack results

14 passed, 16 mismatched and 2 were unresolved. All 32 reached the quest receipt. C18 had missed condition 121 behind 1015–1017 and broadcast 1236. Both are present in these packs. Defense 3382 reaches 18 kills and credit, and 995 speaks and reaches credit. The second still differs in gait, speed and timing.

* For 3639, 3645, 8857 and 1395, raw opcode 490 is a little-endian item GUID followed by remaining seconds. The driver labels these packets malformed. Decoding all 12 bytes links the granted items to their duration fields. Raw 291 indices also match. Fractional reputation spillover uses the adjacent outcomes allowed by the variation rules.
* For 4116 and 5217 the amount and eventual health are fixed. The first visible maximum still arrives paired with the old health before the first tick. Preserve this intermediate value under variation rule 3. For the three level-ups, compare skills by skill identity, then check UNIT_FIELD_BASE_HEALTH separately from maximum health. UpdateFields_1_12_1.h:102 and Player.cpp:3286 require field 163.
* The line ending for the next quest in 8303 already differs in the SQLite source. The import preserved the supplied LF. The reference sends CRLF. This is a source discrepancy, with no evidence of additional trimming by this build.
* The pack opening for 3382 lacks buffs 1032 and 1006 that both references have on 8378. Core casts 1006 after one second. In 5096, 13 different hunters each cast 17164 once and create one hound. Both reference populations open with their hounds already present. Cold initialization explains those extra casts. The 5096 player cast of 16989 independently lacks the destination. For 3382 the other timing and movement differences remain unresolved.
* The 29 item now counts down. Its elapsed opening age differs. The extra 170 for creature 1412 during the cast lacks a verified matching history. Keep it unresolved.

## World comparison constraints

The first 3382 World replay was stopped after more than nine minutes. Its client requests reached 148.55 simulated seconds, followed by the next wait until 215 seconds. The 82 captured monster moves span 203,375 ms in spline timestamps. This shows continued progress. The test transport advances at most 50 ms per debug_native_project call (transport.rs:1062–1086). The conformance clock collects schedules and constructs a priority queue each step (module/src/time.rs:350–370). The scenario needs at least 4,390 such calls through its final request alone. The observation supports high replay cost on a populated World. It does not establish a live server loop.

Corrected World attempts were restricted to mismatches and unresolved draws, at most five per batch, with a 120-second limit each. Preserve partial attempts separately.

## Corrected copies

Of 18 attempts, 16 ran through receipt. No copy turned a pack mismatch into a pass. The same 15 completed mismatches still failed. Defense 3382 and escort 309 timed out. The latter shows two kills without the earlier invalid 406, but the decisive credit window was not reached. The World copy of 29 lacks the static creature that emits the required emote. Treat that difference as a snapshot observation only.

* In 29 the references and pack contain 11799 at both positions. The copy has the fixture at (7853.95, -2212.30) but lacks the static creature with low GUID 42333 at (7874.23, -2224.18). That static creature sends emote 4 in the pack and both references. The snapshot builder reloads spawns after waiting for population and checks only definitions. A short delay did not suffice for population. This also affects nearby actors in 5096.
* In 1687 the copy puts the pet at owner Z and does not send the later follow movement. The full source test omits the separate terrain import used by the pack. In 995 the copy restores credit timing but neither gait packet. In 2118 the copy casts 1604 and reaches trap credit 150 ms later than the pack, both with the same wrong trap height.
* Remaining differences in the two paths include independent movement, visibility, combat rolls and clock phases. No change of verdict follows from these alone. Use packs with movement confirmation, terrain and dependency readback for the next sample. Before relying on a dynamic copy, require the relevant live actors and a settled population **after** the final reload.

The causes table groups the 16 pack mismatches. Classification a means a previously reported discrepancy persisted on C29. Classification b means a separate discrepancy behind the original one. Classification c means the observed difference is new relative to C18. The sole column counts cases with no other established cause. Later fixes are outside this run.
