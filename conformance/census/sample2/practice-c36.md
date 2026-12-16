# COMBINED36 practice on the 50 + 50 disclosed draws

This diagnostic does not change the [failed C30 score](partial-c30.md) or the movement rule. Both indexed runs used 6f68db09ef70fd32311d83446c3424a1f4d3aed1 and Wasm fad12d8631a61f1f6553e7a0977427e45175fcb5c0211584cefb1d0feaac22d2 with the C34 export and fresh databases. The first five C35 spell pairs were set aside when C36 became available.

The first 20 C36 pairs skipped the returning player's saved energy. We retained those attempts and repeated them with the same setup as the other 80. Before connecting we staged field 26 from the indexed reference CREATE and read it back from both the character and the live entity. All 200 reads of each table returned 100. This checks the replay starting state. It cannot test whether an earlier logout would have saved energy.

No remaining differences in compared player fields, inventory, skills, learned spells or cooldowns. Spell and creature target levels differed on 2 and 31 draws respectively. All were within the template range. Core's temporary spawn uses the minimum roll. No rate test was made. Three creature openings included a second 150 only on the reference. Five creature openings differed on current mana, four also on maximum mana at different levels. One same-level current mana difference was 653 versus 710. One different-level target also differed on fields 36 and 131.

* **Spells** had 18 strict action matches. All 18 cleared opening and movement too. An additional 22 crafts matched on product, changed slots and creator sequence after GUID binding. Neither count establishes complete legal parity. The remaining ten consist of three fights with participant movement differences, two 336-only contrasts, one each involving 169 with 337, the missing child 306 and parent on 336, the 306 recipient count, 499 alone and 169 alone. One of the fights had a missing GO destination (66 versus 2). No later fixes are credited here.
* **Creatures** had zero strict matches. All 50 differed on involved movement. Thirteen also had a repeat-stable difference in at least one of the other inspected event sequences. Counts overlap. These include six pushback count differences, three tap histories ([13] versus [12, 13]), two additional attack stops and four changed ability sequences. One interrupted pressure spell succeeded on Core. Different legal branches can change all of these counts.

## Movement audit

No route required a buildable mesh. Of the 100 draws, 47 spells had no creature movement. Three spells and 45 creatures moved over missing map files. Five remaining creatures crossed three centres with constant −500 terrain, water at zero and no tile on two generation attempts. All used the same fallback on both sides. We retained the original captures.

The 50 fixture subjects sent 130 and 127 opcode 221 packets on the references and 67 and 67 on Core. Compare each indexed pair, then compare the references independently. Align the nth walk, run, stop and stationary facing command per participant in wire order, allowing checkpoint crossings in the alignment. Count only common checkpoints for receipt deltas. No packet was matched by nearest time. The comparator still requires exact involved movement. These extra measurements diagnose its failures.

| Subject contrast | Core draws | Indexed packet contrasts | Reference vs reference draws | Reference packet contrasts | Draws in both |
|---|---:|---:|---:|---:|---:|
| Later first run after 316 by over 100 ms |45|90|0|0|0|
| Missing stop |40|69|15|15|15|
| Missing walk |30|57|1|1|1|
| Missing run |6|12|1|1|1|
| Extra stationary facing |7|15|0|0|0|
| Different origin |39|79|40|68|39|
| Different destination |39|102|41|84|39|
| Different duration |47|118|41|84|39|
| Same endpoints, Core 1 ms shorter |8|16|0|0|0|
| Effective speed gap over 0.1 yd/s |4|6|1|1|1|
| Changed gait notification sequence |5|8|3|3|3|
| Different arrival within checkpoint |46|114|48|102|46|
| Arrival difference over 100 ms |42|76|7|9|5|
| Different checkpoint |2|5|4|7|1|
| Different order against common combat markers |1|1|1|1|0|

For missing and extra commands the reference self-check counts either direction. Gait counts compare entire 781/782 streams per run. Order uses common occurrences of 304–306, 316, 323–324, 352, 464, 501, 781–782 and 815 by checkpoint and actor role. Speed uses decoded polyline length divided by wire duration, excluding stationary moves. The 0.1 threshold is descriptive. Spline IDs and unanchored network arrival times do not prove a gameplay defect.

Only 46 subjects had 316 and a comparable first run in the same checkpoint on both sides. Of those, 45 showed the delay in both indexed comparisons. Both references had an anchor in 49 draws. None of those pairs differed by more than 100 ms. Core delays concentrated at 150, 250, 400 and 500 ms. Check pursuit dispatch before tuning speed. For identical paths also check the initial millisecond in MoveSpline.cpp line 127.

Both references sent an opening movement in 40 draws. Core sent none in either run for 28 of these. A stop occurred in both references on 27 draws and in one on 13. Core sent none. An unfinished wander may need interruption, while a completed wander does not. Do not infer 40 mandatory stops. Destination, duration and origin often varied even between references. A legal range would need a source-backed path, interrupt state and timing test before any exemption.

The only secondary movers were pets (GUID type f140). Across the sample each reference sent two kind-0 moves, in approach 2 and then approach 3 or 4. Each Core run sent one kind-4 facing command at aggro. These six packets are separate from the subject table.

## Worked examples

Times are milliseconds from the named checkpoint. Coordinates are relative to spawn. Each cell shows observed events in order. No best-of comparison was used.

| Event | Reference 1 | Reference 2 | Core 1 | Core 2 |
|---|---|---|---|---|
| A opening walk at 2.5 yd/s | +781, 1315 ms | +780, 684 ms | absent | absent |
| A aggro stop | +76 at (−0.77, 0.64) | +77 at (−0.35, −0.66) | absent | absent |
| A aggro run at 6 yd/s | +76, 3624 ms | +77, 3693 ms | +400, 3749 ms | +250, 3749 ms |
| A reaction to run | 0 | 0 | 400 | 250 |
| B straight run 22.5 yd at 8 yd/s | +65, 2813 ms | +38, 2813 ms | +400, 2812 ms | +250, 2812 ms |
| B reaction to run | 0 | 1 | 400 | 250 |
| C approach | step 4 +0, 4.5 yd run then stop | step 3 +982, same run then stop | step 3 +500, stationary facing | step 3 +650, stationary facing |

The two C reference moves were 563 ms splines, each stopped immediately at spawn. Both Core facing commands lasted 1 ms. The reference checkpoint boundary varied. That alone cannot establish an ordering error.
