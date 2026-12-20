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

## Stone of Binding

The seven packed runs with no preceding movement all start at their CREATE
positions. Movement flags are 256 (walk mode only), with no active spline,
elapsed time or duration. None provides evidence of an interrupted leg.
Together with the 24 matching stop positions and nine completed endpoints,
this accounts for all 40 packed run starts. The evidence does not establish
hidden movement state between packets.

The apparently incidental object in 15 reference openings changes the
walk-hit prediction. All 15 have entry 141857, Stone of Binding, client type
10 (GOOBER), display 2710, unit scale, zero yaw and READY state 1 at
(−4861.5, 1500, 480.6260070800781). GameObject.cpp 2350–2368 enables a
ready non-chest model. The saved display lookup resolves to
`G_Stonesofbinding.m2`. Its collision file has 17 vertices and 24 triangles,
SHA-256 `6983cdbfc60df9a72739ecbe7d5dae3ca021817131d3a064f81aaa3d21e87629`.

The diagnostic casts a ray from the player's last position toward the
attacker's launch position, with the horizontal part of the query at
mesh Z 480.85302734375 plus one yard. Transform to the model's coordinates,
take the closest positive triangle intersection on the 4.5-yard segment
and subtract 0.1 yard on a hit (Map.cpp 3264–3278, DynamicTree.cpp 242–273,
GameObjectModel.cpp 156–178). The heading and ray length come from the
starting positions and reach fields, independently of the observed endpoint.

| Disclosed pair ordinal | First approaches | Ray hit distance (yd) | Predicted reach (yd) | Observed reach (yd) |
|---|---:|---:|---:|---:|
| 11–15 both | 10 | 1.66897 | 1.56897 | 1.56885 |
| 16 first | 1 | 1.67285 | 1.57285 | 1.57288 |
| 16 repeat | 1 | 1.66836 | 1.56836 | 1.56836 |
| 17 first | 1 | none | 4.5 | 4.50007 |
| 17 repeat | 1 | none | 4.5 | 4.49990 |
| 18 first | 1 | 1.67337 | 1.57337 | 1.57340 |
| No object | 25 | none from this model | 4.5 | within 0.002 of 4.5 |

Pair 17's first approaches started with the player already 10 and 16 yards
east of the object respectively. Both rays point away. The maximum XY error
for the 13 clipped approaches is 0.00012 yard rounded to five decimals.
This is a mechanism check using the saved model. It does not establish
unobstructed LOS along every path or change the original movement controls.

C42 had no corresponding fixture, staged template key or visible object in
any of these Core histories. The base manifest disables dynamic door models
and the load readbacks contain no model table entries. There is no saved
dump of transient collider rows. No equivalent collider could arise through
normal registration from these inputs. Separately, the full World exports
the type-10 template with gather skill zero, but importer/src/go_model.rs
80–86 and module/src/go_collider.rs 43–49 restrict models to doors, buttons
and chests. The client type stays 10 under module/src/gameobject.rs 439–445.
The asymmetric openings prevent attributing the C42 differences to those
filters. No attempt or score has been changed.
