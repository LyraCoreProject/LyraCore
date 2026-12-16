# Creature white crit decision, frozen before the next practice

Use **only the first fresh creature practice on COMBINED42 or later**, all its
preselected cases and both indexed histories together. Retain every attempt,
including failed setups. No replacement, optional stopping, pooling with prior
runs, or rerun to improve the number. Keep the C39 result and its original
[paired flag](swings-c39.md) published regardless of this decision.

Use the same single receiver and bound subject as rates.py. Count each
creature-to-player white attack once (330, spell 0, including misses and
avoidance). Count critical hits by bit 0x80. Record the pre-swing inputs
independently of the outcome. Use the actual NPC level for that target,
current player Defense including bonuses, active modifiers, stance and
applicable attack-table bands. Do not substitute a skill cap or template midpoint.

For each attempt i, p_i is the fraction of integer rolls 0 through 9999
that return critical on the pinned table, after earlier bands. For ordinary
standing victims use 5 percent plus attacker crit and victim crit-taken
modifiers plus 0.04 percentage points per point of NPC weapon skill
(5 times effective level) minus current Defense. Floor at zero and truncate
to basis points after single-precision arithmetic. Apply forced outcomes
before the ordinary bands, including seated players. See vMaNGOS d9173eca
SpellCaster.h:286, SpellCaster.cpp:70–88,116–158,428–730 and Unit.cpp:2552–2594.
Report missing inputs explicitly. An incomplete run or unknowable probability
cannot clear the flag.

Report observed K, attempts N, expected count sum(p_i), and expected rate.
Under independent rolls use the exact Poisson-binomial distribution of X
with those probabilities. Start mass at zero successes and convolve once per
attempt with [1-p_i, p_i]. The two-sided p-value is
min(1, 2 × min(P(X ≤ K), P(X ≥ K))), including equality in both tails.
Use one test at alpha 0.01. If p > 0.01, record C39 as chance and close the
critical-rate flag. If p ≤ 0.01, treat the discrepancy as real and block the
creature score pending diagnosis. This decision does not clear unrelated flags.
