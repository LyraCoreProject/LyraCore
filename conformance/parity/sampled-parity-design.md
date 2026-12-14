# How often does ordinary play match vMaNGOS?

**Proposal.** Start with a 200-action pilot. Aim for a 95% interval within ±2 percentage points for a fixed month of observed play. The Feature Ledger counts Behaviors and gaps. It supplies neither player frequencies nor evidence that two actions have the same effect.

## Whose play counts

Recruit a consenting panel across both factions, classes, level bands, time zones and group sizes. Over 28 consecutive days including weekends, count every player intent in their approved, pinned 1.12.1 reference sessions. Use a proposed Benilla counter that retains pseudonymous session and party keys, intent, context, sequence links and checkpoint inputs. Discard chat text, names and credentials. Validate segmentation against manually labelled sessions before freezing the frame. Publish recruitment, missing sessions and coverage by band. No such frequency data is assumed available today. Without it, label the result a **synthetic benchmark**. Even with it, inference stops at the observed panel.

One action starts when a player submits an intent, including a retry, and ends at its terminal effect or a predefined deadline. A cast includes its ticks, an attack start includes the first swing, and a travel leg ends on stop, destination or mode change. Exclude heartbeats, automatic swings as separate intents, duplicate transmissions, bots, setup, GM and staff activity. Keep refusals, interruptions and unsuccessful attempts. Count each actor once per intent regardless of recipient count.

Assign overlapping intents to the first applicable row below. Freeze a dictionary of activity, verb and content family before counting. Separate families below 0.1% of eligible intents and scheduled exceptional events before computing ordinary weights. Publish their total mass and results by family, including untested families. Draw up to 20 per rare family with a separate budget. Never fold those extra draws into ordinary play.

| Activity in priority order | Illustrative frequency | Main draws | Pilot |
|---|---:|---:|---:|
| PvP including battlegrounds | 4% | 200 | 8 |
| Dungeon and raid play | 8% | 400 | 16 |
| Professions and gathering | 5% | 250 | 10 |
| Economy including vendors, trade, mail and auctions | 7% | 350 | 14 |
| Quest interactions and turn-ins | 15% | 750 | 30 |
| Loot and rolls | 12% | 600 | 24 |
| Social, party and guild | 6% | 300 | 12 |
| Travel and movement | 10% | 500 | 20 |
| Combat, healing and pets | 30% | 1,500 | 60 |
| Other, including inventory and session actions | 3% | 150 | 6 |
| **Total** | **100%** | **5,000** | **200** |

## Draw and estimate

Replace examples with exact frame shares `w_h = N_h / N`. Publish the frame digest, inclusion rules and draw seed. Independently draw `ceil(5000 w_h)` distinct action IDs uniformly within each nonempty activity, taking a census if smaller. Keep repeated players and repeated content at their actual frequency. Freeze the protocol after the pilot and draw fresh from the whole frame. Never replace a difficult draw.

Score each ID once under fixed fixtures, adjudication rules and rate verdicts. Estimate the match fraction as `Σ w_h × matches_h / n_h`. For fixed binary labels, stratified sampling without replacement gives the conservative two-sided Hoeffding half-width
`e = sqrt(log(40) × Σ(w_h² / n_h) / 2)`, omitting census strata. Proportional allocation needs `ceil(log(40)/(2 × 0.02²)) = 4,612` draws. At 5,000, e ≤ 1.921 points. This bounds the aggregate only. Correlated play within the fixed list is fine because we draw individual IDs independently across strata. Sampling whole sessions instead would require a different interval.

Let M be weighted confirmed matches and U weighted unresolved actions. Publish `[max(0,M−e), min(1,M+U+e)]` using the lower and upper binary labels and one 2.5% tail each. Withhold the ±2 headline if the interval is too wide. At 5,000 draws even 0.2 points unresolved can break the target. The interval covers draw error conditional on the scoring protocol. It excludes panel selection bias, instrumentation error and uncertainty in rate classification.

## What earns a match

- Compare the same starting state, requests and affected clients. Require the same acceptance, error reason, packet recipients, causal order, multiplicity and decoded gameplay fields. Allow only published Equivalence Rules such as consistent GUID substitution. Count a wrong reward even when the comparator tags its value as data-dependent.
- Compare health, auras, inventory, money, cooldowns, quest credit, location and ownership where relevant. Check durable changes again after relog via player-visible reads. A matching refusal must have the same side effects, including any costs. A LyraCore crash, missing effect by deadline or extra delivery fails. Broken setup, ambiguous reference behavior or an unobservable required state stays unresolved.
- Use elapsed monotonic time from the triggering request on an unloaded local connection. Propose ±100 ms for immediate responses and ±max(100 ms, 1% of the reference duration), capped at 500 ms, for timed effects. Predeclare the final observation window per scenario through the last expected effect plus one second. Check just before and after cooldown boundaries. Tolerance never excuses changed eligibility or order. Pilot repeated reference runs to identify unstable clocks before fixing limits.
- For random branches require legal outcomes, correct consequences conditional on each outcome and an equivalent rate in the exact context below. Different legal rolls alone do not fail. Unchecked branches or contexts stay unresolved.

## Evidence and tooling

1. Convert each draw into a parameterized scenario with a reproducible prefix, actor roles, deadlines and checkpoints. Benilla supplies ordinary client flows and UI checks. Check disputed client behavior against the stock client. The Headless Client drives protocol scenarios with the independent harness decoder under [ADR 0005](../../docs/adr/0005-1-12-conformance.md).
2. Authors record Golden Traces **only through `argus-record` on Argus**. Batch scenario IDs, retain trace hashes and verify fixture identity. Replay against LyraCore and retain decoded differences for every sampled ID. Reuse evidence only for identical context, inputs, pins and observation windows.
3. Run the [Conformance Audit](../README.md) separately on a clean cold import. Link its dated catalogue results and investigate disagreements. A catalogue pass earns no credit for an unobserved draw. Keep sample weights and classifications outside the scoreboard.

For interactions, restore the prefix and follow the sampled intent through dependent events. For example, form a party, kill a creature, let one member die, distribute loot, check each member's quest credit, then reconnect and transfer maps. Score only the selected intent, checking every affected actor. Separately draw 25 eligible prefixes each for party changes, death, shared loot, quest credit, reconnect, transfer, restart and combined chains. Randomize the interruption around the commit boundary and check for duplicate or lost effects after recovery. Report these 200 stress cases separately, including unsupported restart controls.

## Random outcomes

Keep [ADR 0007](../../docs/adr/0007-statistical-roll-conformance.md) source-derived Roll Conformance checks intact. Add a separate two-server equivalence study. Freeze level, gear, target, table, buffs, cooldown history and eligibility. Count one own-attacker outcome per swing, one specified drop per eligible kill including empty loot, and one proc per eligible trigger. Test cooldown suppression separately. Use independent resets and streams across servers. If trials cluster by fight or loot group, size by independent groups or inflate counts using pilot variance and use cluster intervals.

| Example endpoint | Planning rate p | Absolute margin d | Trials per server per context |
|---|---:|---:|---:|
| Combat outcome category | 50% | 2 points | 21,000 |
| Loot item | 10% | 1 point | 31,000 |
| Proc | 5% | 0.5 points | 64,000 |

For up to ten prespecified endpoints across the study, use Bonferroni 99.5% two-sided score intervals for the difference of independent proportions (at least 95% simultaneous coverage under the approximation). Plan for roughly 80% power per endpoint at equality with `n ≈ 2p(1−p)(2.81+1.282)²/d²` per side, rounded up. Recalculate the critical value for more endpoints and use exact intervals for sparse outcomes. Require every relevant interval wholly inside its margin. An interval wholly outside fails, overlap is unresolved. A common combat trial can supply several categories. Never pool distinct tables or proc conditions. Budget new contexts individually before committing to the main draw.

## Cost and release decision

Planning assumptions, pending the pilot. The recording wrapper serializes builds and locks individual Reference Server instances (remote default six). Reserve two free instances at most, one batch per instance, and run the full audit alone. Queue time is extra.

- **Weeks 1–2.** Build consented counting and sampling (5 engineer-days) and initial scenario templates (5 days). Pilot 200 scripted actions using the illustrative mix at 45 seconds each plus 1,000 trials per random family at 2, 5 and 2 seconds respectively. Allow 5 Argus instance-hours plus setup. Start the 28-day panel after validating the counter.
- **Weeks 3–6, alongside collection.** Budget 10 engineer-days for fixture generation, multi-client checkpoints and recovery controls, 5 for rate classifiers and 5 for weighting, provenance and reporting. Total tooling estimate 30 engineer-days. Price uncovered templates separately at half a day each. Reassess missing actions, feasible tolerances, contamination between instances and actual throughput before approving the main study. Inventory rate contexts across the frozen frame and fix their tests independently of the draw.
- **Week 7 onward.** At the assumed rates, 5,000 actions × 45 s plus 200 chains × 120 s take 69.2 instance-hours. One context per rate row adds `(21000×2 + 31000×5 + 64000×2)/3600 = 90.3` hours. With 20% setup allowance, plan 192 Argus instance-hours, about four days at two continuously available slots or eight at one. Add 15 minutes per 20 rare cases at 45 s each before overhead. Budget comparable separate LyraCore capacity, one exclusive audit window sized from the last full run and two days for adjudication. More contexts, queue delays or missing controls extend this schedule. Stop at pilot if the available budget cannot support the claimed precision.

## Publication

> On [dates], X% of ordinary player actions in [panel] matched vMaNGOS [revision] in observable effect on LyraCore [revision], ±Y percentage points at 95% confidence from action sampling. We drew [n] of [N] actions. [U]% remained unresolved and [R]% of eligible play was rare and reported separately. Rate tests and interaction results are linked independently.

Use X = 100M and Y = 100e rounded outward when U is zero. Otherwise publish the bounds above with confirmed and unresolved shares. Attach per-activity counts, weights, differences, excluded mass, trial intervals, trace hashes and audit ID. Archive the claim against the core, reference binary, World Source, client data/build, patch, Realm defaults, harness, comparator, scenarios and frame hashes. Any changed pin retires the claim for the new combination. Revalidate the frame and weights, refresh affected recordings through the wrapper, rerun comparisons, rates and audit, and issue a new dated result. Redraw if eligibility or the frame changes.

## Decisions

1. Approve the consenting panel and privacy plan, or choose a synthetic benchmark with narrower wording.
2. Accept ±2 points at 95%, the 0.1% rare cutoff and the proposed timing and rate margins.
3. Fund the pilot and reserve up to two Argus instances. Decide on the full study after the pilot prices unresolved cases and additional rate contexts.
