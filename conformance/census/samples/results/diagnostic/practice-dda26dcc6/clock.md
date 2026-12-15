# Disclosed clock calibration, 2026-12-15

Before any hidden spell or creature replay, we checked whether raw packet arrivals on a reference connection could be compared to candidate virtual time. The first and second reference runs already disagree under that comparison. Each count below is the number of draws with at least one absolute difference greater than 100 ms. Immediate keys use the same checkpoint and opcode, spell or refusal identity and result where present. Both references and the candidate must supply the key. Missing events require a separate check.

| Population | Draws with keys | Reference pairs | First reference vs Core | Both references individually over 100 ms from Core |
|---|---:|---:|---:|---:|
| Combat | 88 | 19 | 51 | 16 |
| Spells, partial | 40 | 5 | 16 | 6 |

Creature 5 received the aggro cast start at 153 and 22 ms, compared with virtual time 0. Spell 10 received a cooldown refusal at 57 and 164 ms, compared with 0. Requiring a response within one configured dispatch period plus 100 ms of observation tolerance leaves four of 1,028 reference combat observations and four of 168 reference spell observations outside the window. The combat outliers are two finishers with two observations each. No arrival is discarded. Unobservable dispatch and late arrival still need separate treatment.

For completed player casts we measured the interval from 305 to the same spell's 306 within a single checkpoint, adding observed pushback from 482 to the declared duration. We used the raw 8-byte caster and 4-byte delay when the candidate decoder lacked fields. The first calculation flagged 29 of 218 reference intervals as early, including casts without pushback.

Map.cpp 895–935 and 976–977 process requests before the player update. Unit.cpp 216–223 and EventProcessor.cpp 44–59 can credit the newly scheduled event with the preceding update interval. Spell.cpp 3373–3375, 4098–4106, 7471–7502 and 7748–7752 govern scheduling, countdown, pushback and execution. The disposable reference uses 100 ms map, packet and player update intervals, with no inactive skips. For these countdowns only, the first credited update can shorten elapsed time by up to one update. Completion can occur on the first update at or after the deadline. The original observation tolerance applies once. Absolute deadlines get no credit for earlier time.

The [per-trace checks](../../packs/source_clock.py) then cleared 218 of 218 reference intervals (166 combat and 52 spell) and 111 of 111 candidate intervals (85 combat and 26 spell). Negative controls exercise early and late boundaries, a skipped update, reversed order and a missing response. They retain identical decisions under changes of clock origin. Counts exclude interrupted casts and incomplete interval pairs. They measure timer consistency only. They cannot validate the spell duration field, pushback eligibility or proc rates.
