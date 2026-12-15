# Census movement rule

Use `compare_sample.compare(reference, candidate, action_pass, fixtures, movement)` for login.
The CLI reads the same evidence from `--movement file.json`. For a separate action
checkpoint, pass its ordered pairs of recipient and unpacked 221 body to
`sample_movement.review(left, right, movement)`. Keep every other packet and the
existing action checks. A difference fails. An unresolved observation prevents a pass.
No earlier score changes.

Supply two dictionaries, reference first. Key each by the full decimal wire GUID.
For a target, pet, escort, chase, script or other participant, set `role` to
`target`, `pet`, `escort`, `chase`, `script` or `involved`. Compare these moves exactly.

Certify a creature as `ambient` only after checking the case bindings, all action
targets and interactions, scripts and AI. Record that evidence in `source` and set
`scripted` to false. Use the actual spawn's low `guid`, `entry` and `movement_type`.
Missing bindings, unsupported generators and uncertain roles remain unresolved.
Never derive the movement rule or speed from the candidate's packets.

* Type 1 requires the spawn's `origin` (x, y, z), `wander_distance` in yards and
  effective `walk_speed` in yards per second. Check the template and display overrides
  in Creature.cpp:1237–1258. RandomMovementGenerator.cpp:47–54 draws around the spawn.
  Only ordinary walking qualifies. Count and arrival time are free.
* Type 2 requires the source `route`, a cyclic list of legs including any return legs.
  Each leg gives the wire position, destination, offsets, kind, flags, optional facing
  and effective `speed`. Verify the route independently against the waypoint rows
  and navigation geometry. The initial phase may differ. Leg order, count and speed
  must agree. A waypoint list alone cannot certify intermediate path vertices.

For linear splines, packet_builder.cpp:77–109 and ByteBuffer.h:482–489 encode
intermediate points as signed quarter-yard offsets from the destination.
MoveSpline.cpp:127–134 adds each truncated segment time to an initial millisecond.
Bound the length using each vertex's rounding interval and the endpoint chord.
Allow one millisecond for floating-point rounding. Stops and ambiguous offsets need review.

On the disclosed full-navigation trial, 768 of 771 packets from matching type 1
spawns with a known walk rate passed the geometry and speed checks. Three were stops.
These numbers test the path calculation alone. They do not establish noninvolvement.
