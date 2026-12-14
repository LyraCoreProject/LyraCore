# What the Feature Ledger misses

LyraCore cannot yet substantiate 95% gameplay parity with vMaNGOS. At LyraCore
`45925a88a6f3101b31dc0b057a13f275fe64da88`, the 139 Behaviors list 975 known gaps.
The independent inventory below finds **1,574 entries without a Ledger match** among
5,151 in scope. Another 347 have explicit exclusions. Entries can describe the same
player action at several stages. Counting them as separate bugs would overstate the work.

The mean share of weight with a Ledger match is **86.53%** across 22 scored universes.
The mean with direct implementation evidence under the tests below is **34.17%**.
Giving every partial match full credit raises that figure to **72.01%**. This large
difference points to where we need better evidence. Neither figure estimates how often
a player would encounter a difference. No session frequencies or new comparisons with
Golden Traces entered this calculation.

## What to check first

I ranked findings by whether they can prevent a whole import, affect repeated player
actions or depend on optional settings. The paths below use `src/` for the Reference
Server and repository-relative paths for LyraCore. Each TSV row gives both locations.

1. **Two imports can fail before gameplay starts.** The globals and pets plans request
   `player_dodge_per_agility` and `spell_pet_auras`. The pinned profile lacks both
   contracts. See [the table rows](database.tsv), `src/game/ObjectMgr.cpp:5165`,
   `src/game/Spells/SpellMgr.cpp:2229`, `importer/src/world_import.rs:155,2726` and
   `importer/src/world_import_pets.rs:193,286`. The reader checks the embedded profile
   at `importer/src/world_source.rs:309` and `importer/src/vmangos_profile.rs:9,47-58`.
   The test fixture takes a separate path. The dump has 440 and 23 rows respectively
   by `SELECT count(*) FROM player_dodge_per_agility` and
   `SELECT count(*) FROM spell_pet_auras`. This is a static finding. Exercise both
   plans with the pinned profile before accepting a fix.
2. **Combat, travel and loot need explicit boundaries.** [The six unmapped rules](rules.tsv)
   include path construction, static line of sight, movement speed checks, random item
   properties, threat thresholds and Instance wipe counts. Compare rays and routes around
   the same obstacle first. See `src/game/Maps/PathFinder.cpp:56`, `module/src/nav.rs:704`,
   `src/game/vmap/VMapManager2.cpp:140` and `module/src/vmap.rs:955`. For loot,
   `SELECT count(*) FROM item_enchantment_template` gives 30,602 rows.
   `src/game/ItemEnchantmentMgr.cpp:96-127` uses a floating roll with an inclusive upper
   boundary. `module/src/items/properties.rs:37-56` uses 10,000 possible draws and a
   strict upper boundary. Compare probabilities before claiming a visible difference.
   Threat already has threshold tests at `module/src/threat.rs:926-939` for
   `src/game/Threat/ThreatManager.cpp:343-351`. A Ledger omission can hide working code.
3. **Check 25 replies with no producer match.** Of [180 unmapped replies](packets.tsv),
   155 already have a construction or opcode selection site. Start with dead-target
   attacks and party removal. Compare `src/game/Objects/Player.cpp:17031` with
   `module/src/native/combat.rs:265`, and `src/game/Group/Group.cpp:451,577` with
   `module/src/native/party.rs:601`. Verify recipients and refusals. Compression variants
   can carry equivalent content and need a separate transport decision.
4. **Review settings and staff commands separately from ordinary play.** Settings
   account for 446 unmapped entries. Of 742 unmapped command routes, only
   `.account lock` and `.account password` carry the static `SEC_PLAYER` label.
   See [the command tree and access labels](rules.tsv), `src/game/Chat/Chat.cpp:65-1341`,
   `module/src/gm.rs:145` and `module/src/native/chat.rs:217`. Check default behavior
   before deciding which administrative controls belong in the release target.
   A missing configuration key can coexist with matching behavior at the default.

One further risk sits inside the mapped count. Of 725 bound C++ names, **509 rely on
a shared import gap**. Another 213 appear in a gap by name, two elsewhere in a Behavior
and one uses the Gahz'ranka test. Filter [scripts.tsv](scripts.tsv) for `Ledger via`
and omit `cpp_event` to find the 509. Check each callback and its state changes before
closing a shared gap. For example, [script command 15](scripts.tsv) occurs in 3,277
rows. Both compilers recognize it, but one unsupported parameter can prevent a whole
program from running. See `src/game/Maps/ScriptCommands.h:100`,
`importer/src/eventai_vmangos.rs:1583` and `importer/src/eventai_vmangos_scripts.rs:834`.

## Coverage by universe

The first five numeric columns count members. Unmapped overlaps the first three.
Weight sums the in-scope weights. Strict divides implemented weight by that sum.
With partial adds all partial weight to the numerator as a sensitivity check.
To 95% gives the extra weight required to reach the threshold under strict scoring.
A member can carry several units, so this is a minimum weight, never a task count.

| Universe | Implemented | Partial | Missing | Excluded | Unmapped | Weight | Strict | With partial | To 95% |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| chat_command | 0 | 15 | 741 | 0 | 742 | 756 | 0.00% | 1.98% | 719 |
| client_requests | 292 | 6 | 1 | 166 | 0 | 299 | 97.66% | 99.67% | 0 |
| condition | 60 | 3 | 0 | 0 | 0 | 1887 | 97.93% | 100.00% | 0 |
| cpp_areatrigger | 0 | 21 | 3 | 0 | 0 | 53 | 0.00% | 94.34% | 51 |
| cpp_creature | 0 | 271 | 169 | 0 | 0 | 664 | 0.00% | 52.71% | 631 |
| cpp_event | 0 | 1 | 6 | 0 | 0 | 7 | 0.00% | 14.29% | 7 |
| cpp_gameobject | 0 | 41 | 40 | 0 | 0 | 207 | 0.00% | 44.44% | 197 |
| cpp_instance | 0 | 24 | 0 | 0 | 0 | 24 | 0.00% | 100.00% | 23 |
| cpp_spell | 0 | 76 | 73 | 0 | 0 | 286 | 0.00% | 53.50% | 272 |
| cpp_unbound | 0 | 0 | 0 | 8 | 0 | 0 | n/a | n/a | n/a |
| eventai_event | 34 | 1 | 0 | 2 | 0 | 6180 | 99.66% | 100.00% | 0 |
| eventai_target | 0 | 17 | 13 | 0 | 0 | 7343 | 0.00% | 99.78% | 6976 |
| formula | 2 | 10 | 0 | 0 | 0 | 12 | 16.67% | 100.00% | 10 |
| script_command | 0 | 79 | 15 | 1 | 0 | 15645 | 0.00% | 99.38% | 14863 |
| server_replies | 264 | 0 | 39 | 57 | 180 | 303 | 87.13% | 87.13% | 24 |
| spell_list_flag | 9 | 0 | 0 | 0 | 0 | 1457 | 100.00% | 100.00% | 0 |
| spell_list_script | 0 | 1 | 9 | 0 | 0 | 12 | 0.00% | 8.33% | 12 |
| spell_list_target | 29 | 1 | 0 | 0 | 0 | 4605 | 99.98% | 100.00% | 0 |
| timer | 1 | 6 | 0 | 0 | 0 | 7 | 14.29% | 100.00% | 6 |
| world_column | 1471 | 94 | 519 | 1 | 170 | 2084 | 70.59% | 75.10% | 509 |
| world_option | 36 | 6 | 453 | 111 | 446 | 495 | 7.27% | 8.48% | 435 |
| world_rule | 1 | 19 | 6 | 0 | 6 | 26 | 3.85% | 76.92% | 24 |
| world_table | 98 | 20 | 55 | 1 | 30 | 173 | 56.65% | 68.21% | 67 |

Each scored universe gets one vote in the mean. This prevents a large table from
deciding the result. It also gives the seven event bindings as much influence as all
requests. Six separate C++ families get no strict credit because a name or ID cannot
prove a callback. Changing the partition changes the mean. Keep these denominators
fixed for comparisons and publish new inventory members separately on each revision.

## How to read a row

Implemented means the cited code meets the narrow criterion for that row. Partial
means a related path exists with a limitation or unresolved comparison. Missing means
the stated scan found no corresponding implementation. Its LyraCore location points
to the searched code or closest related path. Alternate encodings, aliases and
hard-coded behavior can escape these scans. Excluded rows keep their reasons.
A blank Ledger cell on an in-scope row means no match under the rules below.
A populated cell gives one home, sometimes a family-level match. It supplies no
evidence of a passing scenario.

- [Packets](packets.tsv) give one vote to each build-5875 opcode. The roster includes
  384 CMSG and 81 bidirectional MSG requests. It tracks unhandled, invalid, never
  dispatched and administrator-only cases separately in the rationale. Of 360 SMSG
  names, the scan found 304 possible producers and excluded the administrator-only
  WHOIS reply as well as 56 without a producer. [The scanner](packets.py) looks for
  packet constructors, movement opcode choices, typed call sites, Rust dispatch and
  reviewed numeric encodings. Optional and debug paths can count. A constructor can
  be unreachable. Ledger matches use the opcode number, a gap naming the opcode or
  the movement acknowledgement gap. Compare [the request roster](../client-requests-5875.tsv)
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
- [Rules](rules.tsv) give one vote per reachable command table handler, option and
  selected rule. [The generator](rules.py) follows nested chat tables including default
  handlers, before database overrides. It compares player and GM parsers. Options
  come from active assignments in `src/mangosd/mangosd.conf.dist.in` and literal
  setConfig calls in `src/game/World.cpp`. An exact Module settings read counts,
  a related control gets partial credit. Ledger matches use option names in scopes
  and gaps plus reviewed aliases. Deployment and diagnostic exclusions follow
  the explicit pattern in the generator. The 45 gameplay probes are a curated sample.
  The combat rating field at `src/game/Objects/UpdateFields_1_12_1.h:300` does not
  establish a rating conversion table. The attack probe follows the actual roll at
  `src/game/Objects/SpellCaster.cpp:428` and `module/src/combat/attack_table.rs:380`.
- [Subsystems](subsystems.tsv) routes all 528 C++ source and header files under
  `src/game` to 65 review groups by directory or top-level file stem. It points to
  the nearest LyraCore review location. [The check](subsystems.py) fails on an
  unassigned group. This index earns no implementation credit. New rules inside an
  existing file still require review.

## What would justify 95%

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

[The proposal file](proposed-ledger.toml) groups 1,574 entries into 393 proposed
gaps under ten Behavior drafts. Each `members` list joins to the TSV by
`universe/member`. The first citation anchors the group. The other rows supply
individual citations. These are review drafts. Confirm suspected omissions, attach
replies to existing Behaviors where possible, and split unrelated cases before
landing. Remove the grouping fields and supply the required source symbols,
scenarios and verification rungs under [schema version 1](../README.md#schema-version-1).
Do not file a code defect solely because a comparison is missing.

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
paths and line bounds, positive weights and exact proposal membership. It prints the
coverage table, writes the proposals and hashes the sorted source paths and contents.
The source fingerprint is `fc75da38afc0c2c25762d518c686c46595551faa3623a486b73205e6b2698b2f`.
The SQLite SHA-256 is `a8ce8ecc8e9c9d00dfe23321d0763cf8aee19677c836f1e1b9acc15fb1fbd5c9`.
