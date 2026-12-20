# Disclosed movement controls

This is a separate implementation of frozen fight rule 7. The straight
corridor checker and all prior verdicts remain unchanged.

For each linear movement on the first 20 disclosed C42 pairs, take the
participant's speed from CREATE and apply subsequent speed updates in packet
order. For flat segments try the direct unsimplified steer from PathFinder.cpp
33, 834, 874, 902–956 and 1140–1145. Use the original endpoints and the same
float32 vertex on both sides of each segment. Encode each offset from the
destination with the near-zero workaround in packet_builder.cpp 91–107 and
the signed rounding in ByteBuffer.h 482. Check duration independently with
MoveSpline.cpp 122–134. The duration never chooses the vertices.

Of 55 packed linear movements on vMaNGOS, 54 matched both the offsets and the
integer duration exactly. One had no flat reconstruction. For each of the 54,
the fixed path failed after either a one-millisecond duration increase or a
one-bit first-offset change, 108 of 108 for the expected reason. This proves
rejection against that individual path only. It does not prove the set of
paths is exhaustive.

The controls supplied no independent evidence for collision, terrain, stop
or reach. All 55 therefore stayed unresolved for full movement legality.
Callers must verify every segment against the matching mesh, ground height
and line of sight, and independently prove the stop and contact predicates
for that actor. Never set exhaustive on the strength of the direct steer
alone. This checker is unavailable for hidden scoring until those checks
have been demonstrated on reference controls.

## Saved evidence for the non-flat start

On disclosed pair 20, reference two, the opening walk arrived at +785 ms.
The packet describes a 95 ms walk at 3 yards/s, ending at
(−4836.6572265625, 1500.0693359375, 480.85302734375). At +76 ms **within
the aggro checkpoint**, reaction, attack start and chase arrived in that
order. The chase starts exactly at the walk endpoint. These two timestamps
use different anchors. The endpoint provides direct evidence of a finished
leg, so absence of an intermediate stop is consistent with completion.

The start is 0.22705078125 yards above the pad floor. The straight witness
constructor requires equal start and end heights and returned no candidate.
For diagnosis only, preserve the actual start, steer horizontally and use
the pad height of 480.6259765625 for subsequent vertices. PathFinder.cpp
440–444 adjusts vertex heights, 834 retains the steering height and
MoveSplineInit.cpp 73–97 restores the actual launch position. This produces
packed offsets 1991, 2023, 2031 and 2039. At 8.000020027160645 yards/s,
the segment contributions are 1000, 1000, 250, 250 and 292 ms. Including
the initial 1 ms gives exactly 2793 ms. The endpoint lies 4.500015 yards
from the player, consistent with the stationary contact distance of 4.5.
This explains the wire values without proving which internal height query
returned the raised starting point. The first reference interrupted a much
longer walk and sent a stop. Both histories remain intact.

### Scope of independent evidence

* The saved pad grid has flat extracted heights and 611 ground samples. The
  matching bb3105c9 tile contains the raised height as a mesh vertex height.
  Clipping each reconstructed XY segment to convex ground polygons and
  combining the resulting parameter intervals covers all 221 segments of
  these 55 packets. This establishes planar support only. It does not prove
  the exact detail-mesh heights, portal traversal or terrain adjustment
  used on every segment.
* Static collision was enabled on the replay copies. Neither the matched
  tile nor the captured packets provide per-segment visibility results or
  dynamic collision hits. Map.cpp 3217–3284 also walks polygon crossings and
  tests dynamic intersections. A successful pull cannot replace those tests.
* Among 40 packed runs, 24 start exactly at the preceding stop position,
  nine at the preceding leg's destination, and seven have no preceding 221
  for the actor. The last group requires checking CREATE motion and elapsed
  state independently. The other 15 packed movements are walks.
* Both actors' reach fields are present throughout. Of the 40 runs, 27
  have stationary contact distance within the existing straight-corridor
  tolerance. The other 13 end about 1.57 yards from the last visible player
  position. The captures alone do not establish target motion at the server
  update, extrapolation or the projected walk hit. These remain unchecked.

No recordings, Core histories, rules or controls were replaced. The original
54/55 diagnostic and 108 negative controls stand. This analysis grants no
movement verdict.
