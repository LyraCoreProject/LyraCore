# Mapping vMaNGOS gameplay to LyraCore

**All 21 scored universes exceed 95% mapped.** Server replies have the lowest
coverage at 295 of 299, or 98.66%. Six entries remain unmapped. The two
[proposed gaps](proposed-ledger.toml) earn no credit in these results.

A map tells us where to inspect a rule, including where the Feature Ledger says
it fails. It cannot tell us whether players see the same result. The average
mapped share is **99.90%**. Strict implementation evidence averages **39.57%**.
Counting every partial match as implemented raises that to **80.13%**.
No new Golden Traces or live play sessions entered the calculation.

## Before and after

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

## Two gaps to append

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

## Six unmatched entries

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
name specific members, evidence and exclusion reasons. A table home applies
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
coverage figures above and leave overall behavioral parity unestimated.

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
paths and line bounds, positive weights and proposed gap fields. It prints the
coverage table and hashes the sorted source paths and contents.
The source fingerprint is `fc75da38afc0c2c25762d518c686c46595551faa3623a486b73205e6b2698b2f`.
The SQLite SHA-256 is `a8ce8ecc8e9c9d00dfe23321d0763cf8aee19677c836f1e1b9acc15fb1fbd5c9`.
