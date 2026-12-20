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
