# 0014. Run a creature when it has something to do

Accepted, 2026-12-23, up to stage 2 (§6). Stage 2 is built and measured. It missed its target, so
stages 3 to 5 are on hold (§4).

The creature pass visits every awake creature of its slice at every firing, whether or not the
creature has anything to do. On a full world most of the pass goes on finding that out.

**A creature with nothing to do waits, and a firing skips the creatures that wait.** State stays in
tables, so rollback, Packages and the durable suites work as they do now.

## 1. What a firing does today

Measured on the alpha.13 Realm on Argus (`0f3484209`, full world), from the pass log of 2026-12-23:
510 firings in the five-second windows of 14 minutes. The number of players online was not recorded.
Means per firing; the last column weights the cadences 4 : 3 : 1, as they fire.

| | Move | Proximity | Sense | Weighted |
| --- | ---: | ---: | ---: | ---: |
| Firings sampled | 250 | 196 | 64 | |
| Creatures visited by idle movement | 1,134 | 1,095 | 1,179 | 1,125 |
| Legs those visits started | 10 | 8 | 465 | 66 |
| Pass, median ms | 69.7 | 79.9 | 134.3 | |
| Pass, p90 ms | 91.9 | 102.6 | 165.9 | |

A firing is due every 125 ms, so the median Sense firing is already late.

| Step | Weighted mean ms |
| --- | ---: |
| Idle movement | 29.2 |
| Sweep (find the awake creatures) | 14.9 |
| EventAI | 14.8 |
| Advance legs | 6.4 |
| Patrol | 5.8 |
| Aggro | 5.7 |
| Maintenance | 3.7 |
| All others | under 1 |
| **Sum** | **81.3** |

- About 6% of idle visits start a leg. On Move firings it is under 1%, and those firings still spend
  23 ms on idle movement.
- Sense firings are slow because about 450 creatures wander in the same firing. That work is real.
  It needs spreading out, not removing.
- How many EventAI and aggro visits change something is not counted. Stages 3 and 4 count it first.

## 2. Decisions

1. **A row says that a creature can be skipped, and until when** (`game_creature_idle_wait`, a
   Volatile Table). A creature without a row is visited, so a lost row costs time and not behaviour.
2. **Only a creature known to be quiet waits.** One that fights, follows, returns home, keeps a
   formation, is distracted or has just started a leg is visited at every firing, as before.
3. **A wait ends at a known time**: the end of the leg or pause, later the next EventAI timer. A
   creature still on a leg from a fight does not wait, because the leg can carry it off its post.
4. **A change from outside ends the wait**: any new leg or turn (`CreatureSpline::store`), a new
   waypoint, entry or map in `WorldEntity::update`, a changed movement intent, a scripted follow, a
   joined group. **New code that makes an idle creature move by any other row must call
   `idle_wait::wake`.**
5. **Each creature has its own beat**, one cycle in the eight of a Sense period, and is visited on
   it even while it waits. If it then has something to do, its wait ends. A forgotten wake-up
   therefore shows as a creature up to 4 seconds late, not as a frozen one. The beat also replaces
   the shared Sense firing as the moment an unobserved creature may start to wander, which spreads
   those 450 steps over eight firings.
6. **Sight will run for what moved.** A unit that moves makes the creatures near it look, at most
   once a second (`PROXIMITY_PERIOD_MICROS`).
7. **Only the sliced world pass uses waits and beats.** A pass at any other interval visits every
   creature, as the durable suites that arm one expect.

## 3. What changes for players and tests

An unobserved creature starts to wander on its own beat instead of together with its slice, as often
as before. When a player walks up to one whose pause is over, it sets off within 4 seconds instead
of half a second. After that it sets off when it did before. Creatures roll in another order, so
conformance traces that hold those rolls may need recording again.

## 4. Measured gain

Stage 2 against alpha.13 on Argus, 2026-12-23: one full world, no players, 4.5 minutes each, one run
each, the old Module first. The machine was busier in the second run (load 5.2 against 1.9).

| | Before | After |
| --- | ---: | ---: |
| Move, median ms | 86.1 | 82.9 |
| Proximity, median ms | 95.4 | 93.3 |
| Sense, median ms | 193.6 | 93.4 |
| All firings, weighted mean ms | 105.5 | 91.2 |
| Idle visits in a Move firing | 1,268 | 386 |
| Legs started in a Move firing | 15 | 75 |
| Idle movement in a Move firing, mean ms | 31.2 | 31.2 |

- **Spreading the wander steps worked.** The median Sense firing no longer overruns its 125 ms.
- **Skipping visits saved about 10 ms a firing.** On Move firings the 60 wander steps that moved in
  from Sense cost as much, at about 0.16 ms each, so idle movement took as long as before.
- **About 14 ms of idle movement in a Move firing follows neither count**, before or after. It is
  not known what it is. This figure and the two above are derived from the table and the leg counts,
  not measured directly.
- An overrun costs more than its own length. The scheduler counts from the time a firing was due and
  skips the slots that passed, so a firing that ends 130 ms after it was due is followed by one at
  250 ms. The share of firings over 125 ms therefore matters more than the median.

A CPU profile comes before any later stage. It should show what the 14 ms is, and what an EventAI
visit and the sweep spend their time on.

## 5. Rejected

- **Creature state in Module memory.** A reducer that returns an error rolls the tables back and not
  the memory, and SQL writes would bypass it. Reads are also not most of the cost: ADR 0012 §11 cut
  unit-row reads from 2,800 to 900 a firing for 25 to 36% less CPU.
- **Creature simulation in the Host.** It splits the gameplay rules over two codebases.

## 6. Stages

Each stage ships by itself and is measured on a full-world Realm against the one before it. The rule
was to stop if stage 2 did not remove most of the idle time on Move firings. It did not (§4).

| Stage | Change |
| --- | --- |
| 1 | The counts in §1. Done from existing logs |
| 2 | Waits and beats for idle movement and patrol. Built |
| 3 | EventAI timers. On hold |
| 4 | Sight for what moved. On hold |
| 5 | Active cells by change instead of a sweep, and leg landings by due time. On hold |
