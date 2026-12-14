# Mapping vMaNGOS gameplay to LyraCore

## Would closing every Ledger gap give players the same game?

**No.** My planning estimate is **roughly 80% to 90% of ordinary player actions**
matching in effect after the 995 current gaps are fixed. Confidence is low.
There is no measured percentage for all gameplay. The estimate assumes the same
build, patch, data and defaults, and a mix dominated by common actions.
It says little about finishing a particular raid or quest chain.

The [Golden Trace breadth report](../breadth.md#summary) clears 95% by weight
in 16 of 19 dimensions. Those weights count uses of a kind. One example can
stand for thousands of uses. For instance, 42 of 87 database command kinds have
a witness, covering 95% of rows. As a planning assumption, if witnessed kinds
span about 95% of ordinary actions and 85% to 95% of those actions also match
on untested inputs, about 81% to 90% of actions match before crediting the rest.
Neither assumption comes from a sample of player sessions. A different mix or
failure rate could move the result outside that range.

| What can still differ | Scale of the uncertainty | Evidence needed |
|---|---|---|
| Individual scripts | The old map gave 507 names a shared import gap. Of 714 in-scope C++ scripts, 91 register multiple hooks and 116 bind multiple IDs. | Exercise each hook and binding, including refusal, reset and death. File a separate gap for each independent failure. |
| Partial matches | 706 of 3,838 scoped rows were partial in the original scan. Command 15 alone represents 3,277 rows. | Replay the actual command arguments, targets and conditions. Compare side effects and the absence of effects on failure. |
| Dynamic SQL, aliases and hardcoded rules | The scan prepares 294 statements and indexes 528 files. It missed native handlers under numeric IDs. After proposals, 43 columns still lack individual evidence. The number of undiscovered reads and branches is unknown. | Capture executed queries on a disposable reference fixture, compare projections with the inventory and review numeric dispatch and hardcoded branches against each pin. |
| Formulas and timers | Only 12 formulas and seven timers were sampled. Ten formulas and six timers have partial evidence. | Compare boundary values, rounding, retries, cancellation and simultaneous expiries under a controlled clock. |
| Random outcomes | Golden Traces witness 16 of 21 combat outcomes and 11 of 15 proc trigger kinds. A witness gives no estimate of a rate. | Run repeated trials for combat, loot and procs at matched inputs. Set tolerances first and compare confidence intervals, including rare outcomes and correlated rolls. |
| Interactions and persistence | Even 139 Behaviors allow 9,591 unordered pairs before filtering for relevance. No inventory measures reachable combinations. | Compare complete Golden Traces across party changes, death, loot, quest credit, reconnects, transfers and restarts. Check saved state as well as packets. |
| Scope and reachability | Eight unbound registrations and 16 proposed compiler cases with no current rows need separate treatment. Four replies still lack a current match. | Recheck bindings when the data changes. Compare decoded packets and stock-client effects, including delivery order and timing. |

These counts overlap. A defensible parity claim needs an independent sample
of player actions stratified by activity and frequency, explicit acceptance
criteria and uncertainty intervals. Include failed attempts and report rare
content separately so common casts cannot hide a broken encounter.

## Individual matches

Gameplay sources match `origin/implementation/unified-gameplay` at
`45925a88a6f3101b31dc0b057a13f275fe64da88`. The comparison uses the 995 gaps
at `c0f0dd568`. [The member review](members.tsv) joins the inventories by
universe and exact member. Its gap numbers refer to the one-based order in
[the 71 new proposals](member-gaps.toml). The [two earlier proposals](proposed-ledger.toml)
remain separate and earn no credit here. No Behavior files changed.

The three columns use identical weights and exclusions. **With families** accepts
the old family matches. **Individual now** requires a specific existing gap,
Behavior or implementation path. **If accepted** adds the 71 proposals.
The means are 99.90%, 94.44% and 99.80%. Three universes fall below 95% today.
All 21 would exceed 95% if the proposals land. None of these scores measure
successful gameplay.

| Universe | With families | Individual now | If accepted | Individual weight now |
|---|---:|---:|---:|---:|
| client_requests | 100.00% | 100.00% | 100.00% | 299/299 |
| condition | 100.00% | 100.00% | 100.00% | 1887/1887 |
| cpp_areatrigger | 100.00% | 100.00% | 100.00% | 52/52 |
| cpp_creature | 100.00% | 95.18% | 100.00% | 632/664 |
| cpp_event | 100.00% | 100.00% | 100.00% | 7/7 |
| cpp_gameobject | 100.00% | 100.00% | 100.00% | 207/207 |
| cpp_instance | 100.00% | 100.00% | 100.00% | 24/24 |
| cpp_spell | 100.00% | 94.89% | 100.00% | 260/274 |
| eventai_event | 100.00% | 100.00% | 100.00% | 6180/6180 |
| eventai_target | 100.00% | 96.62% | 100.00% | 7095/7343 |
| formula | 100.00% | 100.00% | 100.00% | 12/12 |
| script_command | 100.00% | 70.34% | 100.00% | 11005/15645 |
| server_replies | 98.66% | 98.66% | 98.66% | 295/299 |
| spell_list_flag | 100.00% | 100.00% | 100.00% | 1457/1457 |
| spell_list_script | 100.00% | 33.33% | 100.00% | 4/12 |
| spell_list_target | 100.00% | 100.00% | 100.00% | 4605/4605 |
| timer | 100.00% | 100.00% | 100.00% | 7/7 |
| world_column | 99.95% | 95.41% | 97.78% | 1851/1940 |
| world_option | 100.00% | 100.00% | 100.00% | 116/116 |
| world_rule | 100.00% | 100.00% | 100.00% | 24/24 |
| world_table | 99.36% | 98.72% | 99.36% | 154/156 |

The review classifies all 725 bound C++ scripts. It found a specific native
implementation path for 470, a specific existing gap for 224 and new gaps for
20. Nine staff spells and two inactive callbacks leave the denominator. The
inactive cases are the old Warrior Blood Fury penalty and the Stormwind gates
trigger under the shipped progression setting. The 55 additional column
exclusions each have a reason in the review. The staff command tree and eight
unbound scripts remain outside the score.

An implementation match identifies a concrete operation in the named script.
One script gets its binding weight once. A handler for one phase cannot certify
its other phases. A proposed defect takes precedence over an implementation
match for the same member. For example, the Argent Emissary menu works for
16285 and misses 16359. The script loses both units until the proposal lands.
A command with a missing variant likewise loses its full weight. That is why
12 commands account for 4,640 units of missing individual coverage. The score
does not predict 4,640 failed executions.

| New work | Gaps | Examples |
|---|---:|---|
| Creature scripts | 12 | Gluth’s Decimate on living players, Jeklik’s bat wave and the flying rider’s separate bombing attack |
| Script commands | 17 | 12 variants with separate fixes for distinct field, flag and faction operations |
| EventAI targets | 20 | Threat ordering, owner fallback and target selection by spawn GUID |
| Spell List callbacks | 6 | Five speech callbacks and Arugal’s delayed movement |
| Spell scripts | 8 | Cannibalize animation, Shadow Flame and battleground banners |
| World Source and quest fields | 8 | One taxi table contract, six quest packet fixes and the source item check for quest loot |

Four commands and twelve selectors have no matching rows on this pin.
Their proposals describe compiler capabilities. The two Res Fixer templates
also lack a primary spawn. Prioritize observed content separately. For example,
a Character on quest 498 cannot obtain the Dull Iron Key through the source
item rule because the Module checks delivery objectives only.

A World Source column needs a named read under contract, a specific reviewed
implementation or a gap covering that field. The six waypoint fields have a
native example in [Daphne’s route](../../module/src/creatures/daphne.rs#L17).
All 19 points, coordinates and waits match. The table has 3,086 rows across
69 entries. That example cannot establish the other routes. After proposals,
43 columns, one table and four replies remain unmatched. The script prints
each key. The 43 columns cover Warden scans (12), creature templates (10),
creature level stats (8), spells (7), display speeds (2) and one each for
item templates, pools, sounds and disabled spells. A missing column match
alone does not establish a gameplay defect.

For the remaining universes the unit already identifies an opcode, table,
setting, rule, event type, condition, slot selector or flag. These retain
their exact aliases, code branches and reviewed probes. A table-level match
does not carry over to its columns in the individual score. In particular,
the 355 taxi transitions fail at the same Source Profile check, so one fix
covers the table, the build selector and four route fields.

## Earlier family baseline

The remaining sections preserve the earlier, broader inventory for comparison.
Its scope predates the 66 additional exclusions above. The earlier mean was
99.90% mapped, 39.57% with strict implementation evidence and 80.13% if every
partial match earns full implementation credit. No new Golden Traces or live
play sessions entered either calculation.

### Before and after

[Before](before.tsv) records the original mapped weight and denominator from
the inventories at `516c61ad5a034a9ee8c170e3458c7c59fac76386` on LyraCore
`45925a88a`. It used only Ledger matches. The new calculation uses Ledger additions
`c0f0dd56856a95a915d4578fd1bb7599d13d54a1`, with 139 Behaviors and 995 gaps,
the revised scope and reviewed implementation matches. The 20 additions are
already in that base. A change in coverage can come from a new alias, evidence
or a smaller denominator without any gameplay code changing.

Mapped weight counts a Behavior or gap once, or a reviewed implementation
when no Ledger home exists. Excluded counts rows, regardless of weight.
Strict counts only implemented weight. With partial also counts partial weight.
All three percentages use the same in-scope denominator within each universe.

| Universe | Before | Now | Mapped weight | Excluded | Strict | With partial |
|---|---:|---:|---:|---:|---:|---:|
| chat_command | 1.85% | n/a | 0/0 | 756 | n/a | n/a |
| client_requests | 100.00% | 100.00% | 299/299 | 166 | 97.66% | 99.67% |
| condition | 100.00% | 100.00% | 1887/1887 | 0 | 97.93% | 100.00% |
| cpp_areatrigger | 100.00% | 100.00% | 53/53 | 0 | 0.00% | 94.34% |
| cpp_creature | 100.00% | 100.00% | 664/664 | 0 | 0.00% | 52.71% |
| cpp_event | 100.00% | 100.00% | 7/7 | 0 | 0.00% | 14.29% |
| cpp_gameobject | 100.00% | 100.00% | 207/207 | 0 | 0.00% | 44.44% |
| cpp_instance | 100.00% | 100.00% | 24/24 | 0 | 0.00% | 100.00% |
| cpp_spell | 100.00% | 100.00% | 286/286 | 0 | 0.00% | 53.50% |
| cpp_unbound | n/a | n/a | 0/0 | 8 | n/a | n/a |
| eventai_event | 100.00% | 100.00% | 6180/6180 | 2 | 99.66% | 100.00% |
| eventai_target | 100.00% | 100.00% | 7343/7343 | 0 | 0.00% | 99.78% |
| formula | 100.00% | 100.00% | 12/12 | 0 | 16.67% | 100.00% |
| script_command | 100.00% | 100.00% | 15645/15645 | 1 | 0.00% | 99.38% |
| server_replies | 40.59% | 98.66% | 295/299 | 61 | 88.29% | 88.29% |
| spell_list_flag | 100.00% | 100.00% | 1457/1457 | 0 | 100.00% | 100.00% |
| spell_list_script | 100.00% | 100.00% | 12/12 | 0 | 0.00% | 8.33% |
| spell_list_target | 100.00% | 100.00% | 4605/4605 | 0 | 99.98% | 100.00% |
| timer | 100.00% | 100.00% | 7/7 | 0 | 14.29% | 100.00% |
| world_column | 91.84% | 99.95% | 1994/1995 | 90 | 73.73% | 78.45% |
| world_option | 9.90% | 100.00% | 116/116 | 490 | 71.55% | 90.52% |
| world_rule | 76.92% | 100.00% | 24/24 | 2 | 8.33% | 83.33% |
| world_table | 82.66% | 99.36% | 155/156 | 18 | 62.82% | 75.64% |

The 5,498 rows split into 3,904 scored and 1,594 excluded. Of 41,278 weight
units, 41,259 have Ledger homes and 13 rely on implementation evidence alone.
Those 13 are four replies, the item property table and five columns, navigation
enabled by default, weighted item selection and the threat switch thresholds.
The [measurement script](measure.py) checks these cases explicitly. A blank
Ledger cell alone never awards credit. Each universe gets one vote in the mean.
The old mean of 86.53% included the chat command universe.

### Two earlier proposals

- **Battleground invitations.** The distribution sets `Battleground.InvitationType`
  to 1 at `src/mangosd/mangosd.conf.dist.in:2932`. The fallback at
  `src/game/World.cpp:787` is 0. The distribution wins. Without a queue settings
  row, [LyraCore defaults to unbalanced invitations](../../module/src/battleground/tables.rs#L103).
  A normal match can start with a difference greater than two. The existing
  [Behavior](../features/battlegrounds/battleground_entry.toml) covers balanced
  invitations but does not record this default mismatch.
- **A chase aboard a Transport.** The Reference Server sends the Transport GUID
  and passenger coordinates at `src/game/Movement/spline/MoveSplineInit.cpp:139-154`.
  [The creature packet](../../module/src/native/creature.rs#L103) uses ordinary
  monster movement. The [existing follower gap](../features/movement/transport_movement.toml#L38)
  concerns getting aboard. The new case starts with both units aboard.

Each `[[gap]]` in [the proposal file](proposed-ledger.toml) names an existing
`file`. Append its description, path, symbol and evidence as one `[[known_gaps]]`
entry. The checker parses the result in memory and rejects an existing description,
missing path or symbol. No Feature Ledger file was changed here.

### Six unmatched entries in the earlier baseline

- [Server replies](packets.tsv) still has four unclaimed opcodes. The Transport
  proposal covers `SMSG_MONSTER_MOVE_TRANSPORT`. Two compressed forms need a
  comparison of decoded contents before filing a player-visible defect. See
  `src/game/Objects/UpdateData.cpp:196-214` and
  `src/game/Server/Packets/ObjectUpdate.cpp:64-79` alongside the LyraCore
  [movement](../../crates/lyracore-protocol/src/codec/movement.rs#L295) and
  [update](../../crates/lyracore-protocol/src/codec/update_object.rs#L336) encoders.
  `SMSG_COOLDOWN_CHEAT` also has a pet path at `src/game/Objects/Pet.cpp:2332-2337`
  and `src/game/Objects/Player.cpp:20992-20997`. The opcode name alone cannot
  justify a staff exclusion. The [spell sender](../../module/src/native/spell.rs#L662)
  needs a corresponding player-triggered case before proposing a gap.
- [The World Source](database.tsv) has one unmatched table and its only column,
  `spell_disabled.entry`. The pinned query `SELECT entry FROM spell_disabled`
  returns 21563. Its latest spell row through build 5875 has attributes 80,
  including the passive bit at `src/game/Spells/SpellDefines.h:836`.
  `src/game/Handlers/SpellHandler.cpp:270` rejects a passive player request before
  `src/game/Spells/Spell.cpp:3387` checks the disabled list. The
  [Source Profile](../../importer/src/vmangos_profile.rs#L52) has no contract
  for the table. A failing ordinary-player case remains unverified.

## Scope and evidence

LyraCore will define its own GM commands. The entire chat command universe,
including player routes in the same command tree, and the command override
table stay in the inventory with exclusion reasons. Player requests for support
still count. Staff tooling, logging, deployment, diagnostics, anticheat and
performance options are outside the Realm settings measure.

Of 606 Realm settings, 116 affect gameplay under the shipped defaults.
[The option review](options-review.tsv) covers the 495 previously scored keys.
The remaining 111 keep their infrastructure exclusions. A unit rate normally
changes nothing. A zero can activate a rule. For example,
`src/game/World.cpp:999-1007` resolves zero to sixteen debuffs for this build,
which [the Module tests](../../module/src/spell/cast/targeting.rs#L4296).
The reviewer grouped several keys under one finding. We applied the decisions
by member, including separate checks for neutral multipliers, disabled modes
and active thresholds inside a single group. The counts of reviewed groups
therefore differ from counts of inventory rows.

[Reply aliases](replies-review.tsv) and [table aliases](database-review.tsv)
name specific members, evidence and exclusion reasons. Only the earlier family calculation passes a table home
to its columns. Three empty optional inputs have no rows to apply on this
World Source. Revisit exclusions on a pin change. The 45 rule probes retain
the Reference Server and LyraCore sites. Two concern operator statistics or
anticheat and no longer count. The default-only filter applies to Realm options.
Player outcomes such as waiting for a premade match still have separate rule rows.

The script families already had homes before this review. Of 725 bound C++
names, **507 rely on a shared import gap**. Filter [scripts.tsv](scripts.tsv)
for `Ledger via` and omit `cpp_event`. The other 218 have a named gap,
Behavior mention or a specific test. The new script text gap names both
`boss_ragnaros` and `mob_anubisath_sentinel` at
[creature_script_behavior](../features/creatures/creature_script_behavior.toml#L906). EventAI targets and commands share
[the script Behavior](../features/creatures/creature_script_behavior.toml#L468),
including [selector refusals](../features/creatures/creature_script_behavior.toml#L534).
For example, command 15 has 3,277 source rows. A compiler branch does not
establish that every parameter combination works. Family mapping gives no
strict implementation credit for a callback or command.

## How to read a row

Implemented means the cited code meets the narrow criterion for that row. Partial
means a related path exists with a limitation or unresolved comparison. Missing means
the stated scan found no corresponding implementation. Its LyraCore location points
to the searched code or closest related path. Alternate encodings, aliases and
hard-coded behavior can escape these scans. Excluded rows keep their reasons.
A populated Ledger cell gives one home, sometimes a family-level match. It supplies no
evidence of a passing scenario.

- [Packets](packets.tsv) give one vote to each build-5875 opcode. The roster includes
  384 CMSG and 81 bidirectional MSG requests. It tracks unhandled, invalid, never
  dispatched and administrator-only cases separately in the rationale. Of 360 SMSG
  names, 56 lack a producer and five more have only staff or unused paths. [The scanner](packets.py) looks for
  packet constructors, movement opcode choices, typed call sites, Rust dispatch and
  reviewed numeric encodings. Optional and debug paths can count. A constructor can
  be unreachable. Ledger matches use the opcode number, a gap naming the opcode or
  the movement acknowledgement gap, followed by the reviewed aliases. Compare [the request roster](../client-requests-5875.tsv)
  and [the scope decisions](../opcodes-out-of-scope.toml).
- [World Source reads](database.tsv) give each table and each column one vote in
  separate universes. [The extractor](database.py) prepares 294 expanded statements
  with SQLite EXPLAIN and records column reads with the authorizer. It handles
  literal WorldDatabase queries, formatted table families, SQLStorage and migration
  metadata. A wildcard counts all returned columns. Dynamic SQL outside these forms
  can escape detection. A field needs both a reader and a contract in
  [the profile](../../importer/manifests/vmangos-4641790.json). A full-row read
  outside the contract gets partial credit. A named projection must select the field.
  A table needs all referenced fields for full credit. Columns inherit a reviewed
  table home, so this measure cannot establish individual field semantics. Deployment
  migration history stays outside the score.
- [Scripts](scripts.tsv) use at least one vote per member. Otherwise the weight is
  the count of matching command rows, event rows, action targets, conditions,
  occupied Spell List slots or bound IDs. Flag counts overlap. Raw counts include
  unused programs. [The generator](scripts.py) selects the latest binding per ID
  through patch 10 or build 5875. It checks every literal registration and GetAI
  assignment against the source counts. The six tables at `src/game/ScriptMgr.cpp:1759-1771`
  and [the LyraCore binding list](../source_coverage.py#L14) have no separate item
  binding. Eight registrations lack a selected binding. EventAI actions share script
  command IDs, so the command rows split out their direct uses rather than counting
  another universe. See `src/game/AI/CreatureEventAIMgr.cpp:327-336` and
  `importer/src/eventai_vmangos.rs`. Event, condition, flag and slot handling count
  explicit translations or evaluator branches. A command or action target branch
  alone gets partial credit because parameter combinations matter. C++ matches
  use script literals, native IDs and named spell overrides. A match on one bound ID
  gives the name partial credit even if other IDs remain unchecked.
- [Rules](rules.tsv) give one vote per eligible option and selected rule.
  [The generator](rules.py) reads active assignments in
  `src/mangosd/mangosd.conf.dist.in` and literal setConfig calls in
  `src/game/World.cpp`. Fixed constants can implement a shipped default.
  A setting can have a Ledger home while its default is wrong.
- [Subsystems](subsystems.tsv) routes all 528 C++ source and header files under
  `src/game` to 65 review groups by directory or top-level file stem. It points to
  the nearest LyraCore review location. [The check](subsystems.py) fails on an
  unassigned group. This index earns no implementation credit. New rules inside an
  existing file still require review.

## What would justify 95% gameplay parity

Keep [the existing release test](../README.md#breadth). Every Behavior needs a
scenario, clean tier 1 evidence and no open core gap. Each Golden Trace dimension
needs at least 95% of its weight. The [pinned breadth results](../breadth.md#summary)
clear 16 of 19. World event mechanisms need at least 21 more weight units
(164 of 194 today), spell proc triggers need 8 (411 of 441), and combat outcomes
need 4 (16 of 21). A trace witness alone cannot establish a random outcome's rate.

For a broader claim, publish the build, intended settings, staff scope and exclusions
first. Review every unmatched row and every family-only match. Add an observable
success and boundary or refusal comparison for each accepted rule. For each universe
divide the weight with passing independent comparisons by all in-scope weight,
including unknowns. Require 95% in each universe and keep the existing release test.
A passing import alone cannot earn credit for the downstream outcome. For overlapping
universes report each score separately. Recheck new source files, bindings and
uncovered branches on each pin change. Until that work lands, report the specific
coverage figures above and label any overall estimate as a planning assumption.

## Reproduce

Use Python 3.11 or newer from the repository root at the stated LyraCore revision
with this directory present. The generators read the supplied vMaNGOS tree and
open the World Source with `mode=ro&immutable=1` and `query_only`. The supplied tree
has no Git metadata. Its stated pin is `d9173eca3ea08dd985c52dabbcc826898d1d0b77`.
The [breadth report](../breadth.md) names World Source
`464179081673cfd240f7ffe7f0daf96bca0b5a70`. Compare the printed fingerprints before
using the counts.

```sh
export VMANGOS="$HOME/.cache/lyracore-scratch/breadth-wave/vmangos"
export WORLD_DB="$HOME/.cache/lyracore-scratch/vmangos-db/sqlite/sqlite-dump/mangos.sqlite"
for task in packets database scripts rules subsystems measure
do
    python3 -B "conformance/parity/$task.py" || exit 1
done
```

[The measurement script](measure.py) checks unique keys, valid Ledger IDs, citation
paths and line bounds, positive weights and proposed gap fields. It checks the member review, simulates each batch of appends in memory and prints the
coverage table and hashes the sorted source paths and contents.
The source fingerprint is `fc75da38afc0c2c25762d518c686c46595551faa3623a486b73205e6b2698b2f`.
The SQLite SHA-256 is `a8ce8ecc8e9c9d00dfe23321d0763cf8aee19677c836f1e1b9acc15fb1fbd5c9`.
