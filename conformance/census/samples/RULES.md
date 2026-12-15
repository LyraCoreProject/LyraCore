# First replay protocol

Freeze these rules, frames, draw order and case files before scoring. This is an entry-weighted synthetic benchmark of two separate populations. It cannot estimate the share of player actions that match.

For each draw keep exactly the first 100 distinct IDs in order. Never exchange, retry for a more favorable branch, or drop a blocked case. Use one frozen Core revision. Save each case digest, reference trace digest and first verdict before inspecting or fixing Core. Require two verified reference recordings, successful setup, the intended positive action and the first replay. Reject a query, a spawn alone, a matched refusal alone or a substituted action as evidence of success. Record unsupported setup, failed recording, incomplete observation and ambiguous reference evidence as unresolved with a reason. A crash on a valid action, missing effect, wrong refusal, illegal roll or missing required branch fails.

Compare all affected units, target, causal order, multiplicity, costs, cooldowns and gameplay fields, including data-classified amounts. Allow consistent GUID renaming and field batching per object. Use 100 ms immediate tolerance and max(100 ms, 1% of duration) capped at 500 ms for timed effects. Preserve eligibility and order. Verify inventory, XP and persistent effects on relog when relevant. Require the cast and its actual hit or legal miss, all applicable ticks and aura removal on expiry, plus a separate refusal without payment. For indefinite auras check persistence. For creatures require attack, retaliation or a documented noncombat response, applicable abilities, death, loot contents or legitimate empty result, and XP or the documented zero-XP outcome. A supplied finisher tests death handling separately from ordinary damage.

## Matches in effect, rates checked separately

Before scoring, bind each context to the pinned world rows and [vMaNGOS d9173eca](https://github.com/vmangos/core/tree/d9173eca/src/game). Use only the alternatives below. Retain the actual draws, inputs, reference and replay consequences and source row or function for every adjudicated difference.

* White swings use SpellCaster::RollMeleeOutcomeAgainst and Unit::CalculateDamage. Only nonempty bands in the actual facing, skill, equipment and level context are legal. Respect avoidance, glancing, critical, block, armor, health and death consequences.
* Casts use SpellCaster::SpellHitResult and Spell::Effect processing. Permit only applicable miss, resistance, immunity or landed outcomes. Use spell_template effectBasePoints, dice and level terms, scaling, mitigation, crit eligibility and rounding. Check health, charges, threat, aura, tick and removal consequences for the realized branch. A miss cannot establish an unobserved required aura lifecycle.
* Ability choices must satisfy the creature_spells or creature_ai_events rows, timers, conditions, targets and script actions. Only enabled chance gates can skip a branch. A deterministic eligible ability absent by deadline fails.
* Use the active creature_loot_template and recursive reference_loot_template groups, quest conditions, exclusivity, chances, min/max counts and creature_template gold bounds. Require guaranteed drops. Check XP against actual levels, rank, rested state and credit. For crafted outputs check the exact spell effect and any allowed random property or extra output against its source rows.

Different legal rolls alone do not fail. Require correct consequences for each roll. Unprovable alternatives stay unresolved. Rate verification is independent of effect parity. Alongside every score give the number of passes with unchecked rates and list each such case, context and roll family. Do not infer probabilities from a single replay.

Report passes, confirmed mismatches, setup failures, unrecorded and other unresolved separately. Give passes/100 with a 95% Wilson interval, the identification bounds [passes/100, (passes + unresolved)/100], and passes/(passes + confirmed mismatches) as a potentially biased completed-comparison rate. Publish separately for spells and creatures.

## Creature reporting amendment after pilots 1 and 2

The original strict result remains final. Report a second result for each creature using the same recordings and first valid replay. For that result alone, exclude SMSG_PARTYKILLLOG (501) attributable to the supplied spell 18761 at the death checkpoint. This is a harness-selected finisher shared by the sample. Preserve all other packets, including the kill log on any other action, the finisher's other effects, death, XP, loot and their causal order. Exclusion cannot turn incomplete evidence into a pass. Apply the same setup, repeat, roll and reporting requirements to both results, with separate denominators, intervals, identification bounds and unchecked-rate disclosures. Document the shared missing kill log once and link affected rows to it.

Pilots 1 (Plaguehound Runt) and 2 (Squirrel) had already shown the missing 501 before this amendment. Pilot 3 (Thaurissan Firewalker) had a diagnostic replay without its AI spell list. That incomplete setup cannot establish a score. The amendment precedes the rest of the creature sample. Keep the recorded finisher and both original pilot results.

## Importer and opening checks after 30 spells and three creature pilots

Use the rows the frozen importer produces at `1263a9aefff4a01265a23b80bc06f78b8675cebc`. Stop before the action if the test seed omitted a required row the importer produced. Preserve and report an omission by the importer itself or a difference caused by Core at login. Continue the draw with those findings and the frozen data. Do not synthesize missing rows to make either side agree.

The frozen importer cannot finish the globals family. Both the combined dry run and the globals dry run reject `cinematic_waypoints` as an unapproved source table at [world_import.rs line 2803](https://github.com/LyraCoreProject/LyraCore/blob/1263a9aefff4a01265a23b80bc06f78b8675cebc/importer/src/world_import.rs#L2786-L2805). The exporter retains the load objects constructed before that call, including login data, and reads independent families separately. Report the import failure once, outside the draw scores. This clarification preserves the original verdicts and exclusions in the [seed audit](results/seed-audit.tsv).

## Creature amendment of 2026-12-15 after the three scored pilots

These decisions apply to all 100 draws. The first three verdicts stand. The reference alone determines which branch applies. Keep earlier attempts and record each change before the first valid Core comparison.

* Observe faction visibility (291), spell execution (588) including extra attacks, and continuing casts, impacts and movement from totems through death, loot and release. Decode the payloads and retain counts and order even when they are optional broadcasts.
* If the player dies before the reference can complete the kill and loot sequence, increase both maximum and current starting health by 30,000 on each side. Keep level, armor, resistances, attributes and all damage rules unchanged. Verify identical opening maximum and current health and the unchanged defensive inputs before accepting the comparison. Use that same increase every time this condition applies.
* On an invalid attack target, use a player of a faction that can legally attack the creature. Never change the creature template. If neither faction can attack, compare creation data, movement or idleness for eight seconds, gossip or its absence and the actual attack refusal. Report the number and identities of these weaker observation cases separately. A refusal alone still does not pass.
* Accept a pressure spell interrupted or prevented by a stun only with packet evidence linking the result to the creature's own ability. Retain the attack and actual retaliation, death, experience and loot checks. Preserve the recorded or forced roll and evaluate it under the existing ability eligibility and consequence rules. An unexplained interruption or an unverified roll remains unresolved.
* When the reference awards no experience, require absence of SMSG_LOG_XPGAIN (464). An extra 464 fails. Keep the finisher, death and loot checks, including when there is no experience.
