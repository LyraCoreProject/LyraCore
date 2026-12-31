# 0012. Measure the unit row, write less of it, and fold modifiers on write

Accepted, 2026-11-30. The maintainer accepted every decision as written: decisions 2, 3, 4, 5a
and 5b are adopted, and decisions 6 and 7 reject the holder table and the dirty-unit set.
[ADR 0013](./0013-volatile-tables.md) takes unit rows out of the commit log, so from its stage 4 only
tick cost argues for a narrow row, and the logged bytes below no longer count.

A Shard runs its transactions one at a time on one writer
([ADR 0006](./0006-relay-motion-in-the-native-host.md)). Every unit lives in one
`game_world_entity` row. A row update logs the old and the new row in full and changes an entry in
every index of the table. So a creature step, a health change and a movement sample each rewrite 91
columns and 12 indexes. Combat then derives each modifier again from the unit's Auras and Items on
every swing. At the time of the review, the repository had no benchmark for this cost.

This record decides a benchmark first, then changes that need no schema migration, then new
narrow tables. Each numbered section ends in its decision. Counts come from the code at
`668435075`. They are counts, not measurements.

## 1. What the row holds today

`WorldEntity` (`module/src/world.rs:95`) has 91 fixed-size columns, 407 bytes of BSATN. Every write
goes through `WorldEntity::update` (`module/src/world/simulation.rs:71`), and an Architecture Test
refuses any other write (`crates/lyracore-source-scan/src/tripwires.rs:962`).

| Group | Cols | Bytes | Columns | Writers and rate | Readers |
| --- | ---: | ---: | --- | --- | --- |
| Pose | 12 | 56 | `map_id`, `instance_id`, `x`, `y`, `z`, `orientation`, `grid_x`, `grid_y`, `cell`, `last_move_ms`, `movement_flags`, `zone_id` | `world::apply_movement_update`: a moving Character at most once a second, plus discrete movement. `creatures/cycle/ctx.rs` `place`: a creature in combat every 500 ms; out of combat a step and a restore every 500 ms, kept after 4 yd. Teleport, spawn, taxi | Every range and facing Gate, AOI (`by_cell`), the creature sweep (`by_grid`), area targets |
| Vitals | 9 | 34 | `health`, `max_health`, `power`, `max_power`, `reserve_power_type`, `reserve_power`, `reserve_max_power`, `dead`, `mana_regen_paused_until_ms` | `combat/damage.rs`: each landed hit (target health, attacker rage). Regeneration ticks, spell costs and energizes, death, Forms | Gates (`dead`), damage, the health and power Relays |
| Combat and work sets | 9 | 43 | `unit_flags`, `target_guid`, `combat_until_ms`, `next_swing_spell`, `overpower_until_ms`, `revenge_until_ms`, `regeneration_pending`, `combat_active`, `simulation_indexed` | `combat::enter_combat` at most every 3 s per unit, `arm_react` on a dodge or a block, selection, queued strikes. `stamp_simulation` stamps the last three on every write | The sweep and regeneration work sets, visibility |
| Sheet | 20 | 80 | `sheet_*` | `spell::recompute_sheet` (`spell/effects.rs:125`), Characters only, on an Aura projection change and 16 other call sites (equipment, level, talent, skill, Form) | `native/view.rs:340` only. `sheet_ap_mods` has no reader |
| Presentation | 8 | 32 | `display_id`, `native_display_id`, `mount_display_id`, `run_speed_mult_bp`, `unit_bytes_1`, `unit_bytes_2`, `dynamic_flags`, `scale_x` | Mount and Form Projections, stand state, sheath, loot flags: rare | Visibility, CREATE |
| Identity and template | 19 | 110 | `guid`, `owner_identity` (retired), `account_id`, `owner_guid`, `type_mask`, `entry`, `level`, `faction_template`, `unit_bytes_0`, `npc_flags`, `base_attack_time_ms`, `armor`, `strength`, `agility`, `stamina`, `intellect`, `spirit`, `godmode`, `stance` (retired) | Spawn, world entry, level-up, template edits, charm: rare | Nearly every reader |
| Character only | 10 | 38 | `player_bytes`, `player_bytes_2`, `player_bytes_3`, `player_flags`, `xp`, `next_level_xp`, `money`, `resting`, `bank_bag_slots`, `death_expire_micros` | XP, money, rest, away and PvP flags, ghost | The private VALUES Relay |
| Creature only | 4 | 14 | `leg_ends_ms`, `wp_target`, `pickpocketed`, `skinned` | Leg start, waypoints, pickpocket, skinning | The creature cycle |

Each `WorldEntity::update` also reads the old row again, stamps the work-set flags, and runs
`aoi::entity_changed` (`aoi.rs:111`) and `native::visibility::entity_changed`
(`native/visibility.rs:327`). For a Character the second hook compares the 20 sheet values, XP,
money and stand state on every write, movement samples included.

SpacetimeDB 2.14 counts index work per row version as the number of indexes, here the primary key
and 11 secondary indexes. One committed update changes 24 index entries. By step 5 the
`owner_identity` retirement (#1467) had removed `by_owner`: 10 secondary indexes and 22 entries
per update. Step 5 left 6, so an update changes 14.

| Index | Readers | Can go |
| --- | --- | --- |
| `by_cell_entry` | None in `module/src`. The playerbots Package reads it (`quest_loop.rs` `search_entities`) | Yes, with a paired Packages change |
| `by_map` | `helpers::area_candidates` past 100 cells, debug `nearest_entity` | Yes, when they read the `(map_id, instance_id)` prefix of `by_cell` |
| `by_grid` | `helpers::entities_near`, `creatures/tick/mod.rs:265` | Yes: `cell` is `grid_cell_id(grid_x, grid_y)`, so `by_cell` has the same key |
| `by_cell` | `aoi.rs:291`, Grant subjects | No. Its comment names a subscription that nothing makes |
| `by_owner` | One caller of `helpers::entity_by_owner` and `native/addon.rs` | Removed with the `owner_identity` retirement |
| `by_entry` | Template edits, EventAI, and the sweep, which lists Characters as entry 0 | No |
| `by_owner_guid` | Pets, guardians, PvP, the health Relay | No |
| `by_regeneration_pending` | `combat/energy.rs:62`, creature recovery | Moves with the vitals (§3) |
| `by_regeneration_type` | `combat/regeneration.rs:160`, on every melee tick. None since #1442, whose melee tick reads only due deadlines | Dropped in step 5 |
| `by_combat_active` | The creature sweep | No |
| `by_simulation_indexed` | `world::backfill_simulation`, which each creature tick runs first. 84 durable-test SQL edits set the flag false so that the backfill stamps the work-set flags again | No, unless those tests change |

**Decision 1.** Drop `by_cell_entry`, `by_map` and `by_grid`. Their readers use `by_cell`. A
committed update then changes 18 index entries instead of 24. Dropping `by_cell_entry` needs a
same-named `LyraCoreProject/packages` branch that moves playerbots off it.

Step 5 dropped those three and `by_regeneration_type`, which had no reader. The dungeons and
playerbots Packages also read `by_map`, in `deadmines_verify.rs` and two playerbots fixtures; the
paired Packages branch moved them to the `(map_id, instance_id)` prefix of `by_cell`.

## 2. Measure first

What exists:

| Tool | Gives | Misses |
| --- | --- | --- |
| `native-host/load.py`, result `native-host/results/full-module-1000.json` | Character movement through the Native Host: delivery latency, Host CPU and memory | Creatures, combat, reducer durations, rows written. The result is from 2026-10-23, before the Host relay of ADR 0006, so it measured a Module path that a permitted mover no longer takes |
| `module/tests/operator_creature_benchmark.py` | `tick_creatures` duration from `/v1/metrics`, and template-edit cost | Its spawns stand at (10000, 10000), away from Characters, so they sleep |
| The creature cycle's pass timers (`creatures/cycle/ctx.rs:33`) | A log line per pass for 5 s of each minute | Rows and bytes |
| The [ADR 0006 runs](./0006-relay-motion-in-the-native-host.md#evidence) | Production scale | Not reproducible on a laptop. Only summary results are published |

SpacetimeDB 2.14 already exposes at `/v1/metrics` the counters a benchmark needs, labelled by
reducer and table: `spacetime_num_rows_inserted_total`, `spacetime_num_rows_deleted_total`,
`spacetime_num_index_rows_inserted_total`, `spacetime_num_index_rows_deleted_total`, and per
database `spacetime_num_rows_scanned_total`, `spacetime_num_index_seeks_total` and
`spacetime_num_bytes_written_total`.

**Decision 2.** Commit `native-host/unit_bench.py` before any restructuring.

- **Setup.** One Disposable Host (`native-host/host.py`, seeded). M = 40 Characters as Headless
  Clients in 4 groups 200 yd apart, with 1,000,000 health set by SQL, so creature hits land and no
  Character dies. N = 800 creatures of one benchmark template with 1,000,000 health and a neutral
  faction, so none aggroes, 200 per group within 60 yd of its Characters, so in active cells. Half
  can wander and half stand. K = 40 engaged pairs through `debug_engage` both ways. The seeded
  world has no navigation data, so legs are straight lines.
- **Outfit** (`--outfit`, added in step 6). By default a Character carries no Aura and one Item
  with no stats, the starting weapon, and a creature carries nothing, so the folds of §5 scan
  nothing. With `--outfit` each Character is a level 60 with its skills at 300, wears 17 Items with
  stats, armor and resistances (every equipment slot but shirt and tabard), and holds 20 Auras: 12
  that the melee folds read (strength, agility, stamina, all stats percent, attack power, crit, hit,
  attack power percent, physical damage done, armor, fire resistance, physical crit) and 8 they
  scan past. Each of the K creatures holds 5 debuffs from its Character (armor, attack power,
  physical damage taken, 2 scanned past), and the template is a level 60 with level 60 damage. The
  Items are Operator Item edits granted with `debug_grant_item` and moved into their slots by SQL;
  the Auras are `debug_fill_aura_slots` rows given their kind, parameter and amount by SQL, which is
  all a fold reads of an Aura. A result records `outfit` only when it is set.
- **Phases,** in this order. Each phase adds only its own activity.
  - `idle`: nobody moves or fights.
  - `wander`: the wanderers wander.
  - `motion`: the Characters move as a client does. They run at 7 yd/s along a 40 yd line and
    back, with a start and a stop at each turn and heartbeats at 2 Hz.
  - `combat`: the K pairs fight. It comes after the other activities, so nothing has to stop a
    fight while another activity runs.
  - `chase` (added in step 5): after the fight is cleared, each of the K creatures is engaged on
    its Character, which runs laps of an 8 yd circle at 7 yd/s and does not fight back. The
    creatures chase and re-plan, mostly within one cell. The fight is cleared again at its end.
  - `idle_end`: after the Characters stop attacking and the fight is cleared, a second idle phase
    shows drift over the run.

  Each phase runs 10 s to warm up and 60 s to measure, in 3 windows of 20 s. Each window
  is stored, and summaries give the median, minimum and maximum. A run fails when an activity
  falls below half its median rate in a window, or when a pair did not wound both units.
- **Records, per window.** For every reducer: firings, which are the count of
  `spacetime_reducer_plus_query_duration_sec`, and the mean, p95 bucket bound and busy time per
  second of that histogram. Also CPU per firing from `spacetime_txn_cpu_time_sec`. A committed
  firing reports two transactions, or only the one with `txn_type="Reducer"` if it saved nothing and no
  subscription or timer reads its live rows. So `spacetime_num_txns_total` does not count firings. Rows and
  index entries written per firing for each table, from the counters above. Rows scanned and index
  seeks per second. The growth in bytes per second of the Shard's commit log files. Host CPU. The
  Module and Host hashes, the commit they were built from, the CPU model, the date and the
  parameters.
- **Costs.** Reducer busy time ranks the largest costs. Rows and index entries are supporting
  detail: SpacetimeDB derives them at commit, with index entries as row versions times the
  indexes of the table, and an update equal to the committed row counts nothing.
- **Bound.** About 7 minutes with the defaults, and `--quick` runs 15 s phases. It starts one
  Host and stops `spacetimedb-standalone` on every exit path. All counts are arguments.
- **Where.** Results go to `native-host/results/unit-cost/<date>-<commit>.json`. Each later step's
  pull request commits a result from the same machine as its baseline and quotes both, with
  `unit_bench.py --compare`. Results from different machines are not compared. A unit test of
  the metric parsing runs with the other `native-host/test_*.py` tests in CI. The benchmark itself
  does not run in CI.

## 3. Narrow rows

| Shape | Tables | Write cost | Read cost | Migration |
| --- | --- | --- | --- | --- |
| A. Full split | Identity, pose, vitals, combat, sheet, presentation | Smallest per write | A reader that needs a unit reads up to 6 rows. About 530 Module sites and the Packages change | 2.14 cannot remove a column, so 72 columns retire in place |
| B. One row, hot columns out | `game_world_entity` keeps everything except the pose and the vitals | A pose write logs 104 bytes, a vitals write 70 bytes, against 814 | A reader that needs only a position or only health reads a smaller row. One that needs both reads two | 19 columns retire in place |
| C. One row, fewer indexes and writes | `game_world_entity` unchanged | 814 bytes, 18 index entries | Unchanged | Index removal only |

**Decision 3.** Shape B, but only after §10 steps 1 to 6, which split nothing. Ship each table
only when the §2 benchmark, run after step 6, shows the reducers that write it among the three
largest by busy time, with its rows written as supporting detail.
Shape A is rejected: reads outnumber writes, and it multiplies them.

**The gate after step 6** (measured 2026-12-03 at `67d508067`, the head of #1515 on `main` at
`6cbf3640a`; the full §2 benchmark, plain and `--outfit`, `--repeat 2`, results
`native-host/results/unit-cost/2026-12-03-67d508067-*.json`). Three reducers carry the work. Busy
time per second, the two identical runs side by side:

| Phase | 1st | 2nd | 3rd |
| --- | --- | --- | --- |
| `idle`, `idle_end` | `tick_creatures` 53 to 69 ms/s (6.6 to 8.6 ms a firing, 8 a second) | `tick_melee` 0.9 to 1.4 | `tick_duels` 0.3 |
| `wander` | `tick_creatures` 56 to 70 | `tick_melee` 0.9 | `tick_duels` 0.3 |
| `motion` | `tick_creatures` 54 to 75 | `native_world_motion` 6.1 to 11.1 (0.12 to 0.21 ms a firing, 49 a second) | `tick_melee` 0.9 |
| `combat` | `tick_creatures` 59 to 62 | `tick_melee` 12.9 to 19.6 (1.3 to 1.9 ms a firing, 10 a second) | `tick_duels` 0.3 |
| `chase` | `tick_creatures` 62 to 69 | `tick_melee` 10.7 to 17.2 | `native_world_motion` 4.2 to 7.2 |

`tick_creatures` busy time differs by up to 38% between identical runs, the others by up to 18%.
Read literally, the gate passes for both tables: `tick_creatures` and `native_world_motion` write
pose columns, and `tick_melee` and `tick_creatures` write vitals, and each is among the three
largest in some phase. The rows they write are not where their time goes:

- **Writes are a small part.** A unit-row update costs 18 to 30 µs (step 6's timed reducer).
  `tick_creatures` updates 9 unit rows a firing while creatures wander, 6.7 in a chase and none
  while idle, so 2 to 4% of its 6.6 to 8.7 ms; it costs 6.6 ms a firing with nothing to write.
  `tick_melee` updates 6.4 to 6.8 a firing in combat, mostly health, power and the combat flags:
  6 to 16% of a firing. `native_world_motion` updates one per movement sample: 9 to 25% of a
  0.12 to 0.21 ms firing. A narrow row makes each write smaller (104 or 70 bytes logged against
  814), not free, so these shares bound the saving.
- **Reads would multiply.** A scratch build counted the unit rows each hot reducer reads, by
  call site. `tick_creatures` reads 2,800 a firing while idle and 3,200 in combat, about 3.3 for
  each of the benchmark's 840 units, which confirms the review's 13 per 500 ms in §9. By the
  columns each site uses: 26 to 30% need only pose columns (the sweep's `by_cell` scan, once it
  tells creatures by the guid), 32 to 36% only other columns (EventAI intent, definition and
  facing), and 33 to 34% pose and other columns together, which shape B turns into two reads.
  No hot site needs vitals alone; the damage path reads health with the unit's other columns.
- **Bytes.** The `motion` phase writes almost nothing but unit rows: 20.5 kB a second for 49
  updates, about 418 bytes each. At that size unit rows are about 97% of the bytes written in
  `motion`, 80% in `wander`, 60% in `combat` and 57% in `chase` (20 to 101 kB a second). A narrow
  row would cut most of that, but no measured cost depends on it.

**Decision 3, after the gate (2026-12-03).** Neither table is built.

- `game_unit_vitals` is **withdrawn**. Its writers spend at most 16% of a firing on unit-row
  writes, no hot reader needs vitals alone, and the damage path would read two rows.
- `game_unit_pose` is **held** with a new gate. Its write saving is at most 2 to 4% of
  `tick_creatures` and 9 to 25% of `native_world_motion`, and a third of `tick_creatures`' reads
  would become two. Its one real gain is the sweep: 840 pose-only reads a firing of 814-byte rows.
  It reopens when, after `tick_creatures` stops re-reading each creature's row (below), the
  sweep's `by_cell` reads are among the three largest costs of an idle or wandering firing.

The largest cost on this benchmark is now `tick_creatures` re-reading unit rows: besides the
sweep, each awake creature's row is read again by its EventAI intent (600 a firing), its idle
movement (400), its definition (200), its facing (200), its EventAI actor (200), its follow target
(200) and its senses (100). With about 200 awake creatures a firing, passing the row through the
cycle, or holding unit rows for one firing as 6b holds Aura rows, would leave one read each and
remove about 1,700 of the 2,800 reads a firing without changing an outcome.

The tables afterwards:

| Table | Key | Columns | Bytes | Indexes | Hook |
| --- | --- | --- | ---: | --- | --- |
| `game_world_entity` | `guid` | Identity, presentation, combat flags, Character and creature columns, `dead`, `zone_id` | 407 | Primary key, `by_entry`, `by_owner_guid`, `by_combat_active`, `by_simulation_indexed` | `visibility::entity_changed` for its own columns. AOI refreshes on an `npc_flags` change |
| `game_unit_pose` | `guid` | `map_id`, `instance_id`, `cell`, `x`, `y`, `z`, `orientation`, `movement_flags`, `last_move_ms` | 52 | Primary key, `by_cell (map_id, instance_id, cell)` | `aoi::entity_changed`, cut to the pose: viewer cell and subject cell |
| `game_unit_vitals` | `guid` | `health`, `max_health`, `power`, `max_power`, `reserve_power_type`, `reserve_power`, `reserve_max_power`, `regeneration_pending`, `is_character` | 35 | Primary key, `by_regeneration (regeneration_pending, is_character)` | The health and power parts of `visibility::entity_changed`, and Character regeneration activation |

`dead` stays in the unit row because it changes rarely and nearly every Gate reads it with the
unit's identity. The vitals writer stamps `regeneration_pending` from the vitals and the unit's
`dead`. `grid_x` and `grid_y` retire because `cell` carries them. The new tables are private:
the Native Host subscribes to none of them, and the Operator reads private tables.

SpacetimeDB 2.14 refuses to remove a column (`RemoveColumn` in `spacetimedb-schema`
`auto_migrate.rs`). Its Rust table macro names a column after its field
(`spacetimedb-bindings-macro` 2.14.0 `sats.rs:63`), and the explicit names it emits cover only
tables and indexes (`table.rs:1642`). A `retired_` field rename therefore plans as a removed column,
and 2.14 refuses it. A moved column keeps its name and its last value in `game_world_entity`, and an
Architecture Test refuses reads of it, as `retired_owner_identity_tripwire` does.

## 4. Position from the leg

A unit on a leg is described by its `game_creature_spline` row, and clients interpolate it. Legs
move creatures, Package Characters (bots) and a Character during a Charge. Until step 4 the
creature tick stepped `x`, `y` and `z` every 500 ms and wrote the stored row back when the step
was not worth keeping. The 2.14 datastore treated the restore as an undelete, so no commit log
entry remained, but the two writes and their four hook runs happened in the transaction.

**Decision 4.** Read a unit's position as its Leg Position. A creature's stored pose holds the leg's
start, which is where the client draws the creature when the leg begins. It is written again only
when the leg crosses a cell, lands, halts or is replaced. A Character on a leg, a Package Character
or a Character during a Charge, is written at every advance firing. A Charge follows these rules:
it does not store its landing as it starts the leg.

- `world::position(ctx, &unit)` returns the point and heading that the unit's spline gives at the
  transaction's timestamp, and otherwise the stored pose. It costs one primary-key seek on the
  spline.
- Callers: combat range, reach and facing (`combat/swing.rs`, `combat/reach.rs`,
  `combat/attack_table.rs`, `combat::refresh_leash`), cast range and line of sight
  (`spell/cast/targeting.rs`), area targets after `helpers::area_candidates`, Ground Areas, the
  creature cycle's aggro (arrival aggro included), assistance, threat and Spell Lists, CREATE,
  interaction range (gossip, vendor, loot, pickpocket, skinning), and Packages through
  `actor::position`. AOI keeps the stored `cell`, which stays exact because a crossing writes it.
- The advance pass (`creatures/cycle/mod.rs` `advance_legs`) samples each leg and writes the pose
  only on a cell change, a landing, or a halt for an obstruction or a movement block
  (`tick::leg_write_due`). `PERSIST_MAX_DRIFT_YD` is for Characters' client movement.
- The pass reads every spline in scope in each of the 4 firings per 500 ms
  (`CtxWorld::legs_in_flight`, `creatures/cycle/ctx.rs`). Step 5 measured a private
  `game_creature_leg_due` row that would let it seek due legs, and did not adopt it (below).
- A reader of the stored columns sees the leg's start or its last cell crossing, up to a cell
  diagonal plus one firing behind. The `disallowed_fields` lint and `stored_position_tripwire` keep
  such reads to listed files.
- `path_obstruction` checks, at every firing, the path a leg on a path covered since the point it
  drew one firing ago, and halts the mover at the start of the first blocked segment, at most one
  firing back. A segment passed before that is behind the mover: a door that shut behind it does
  not halt it.
- A path planned on other navigation data halts a creature where the client draws it, and a
  Character at its stored position, which a playerbots test requires and which is at most one
  firing back.

Step 4 settled the points that the review of step 3 left:

- `LegsInScope`. The advance pass reads every leg in scope at every firing, because it must see
  each cell crossing and each obstruction no later than before. The cycle therefore knows from
  that scan which units are on a leg.
- Leg starts. `leg::begin` and `leg::face` first move the mover to where the client draws it, so
  every leg start, every re-plan and every facing starts there. The cycle's `chase_navigate` and
  `navigate`, `move_away_from`, the Charge and the back-off plan from the Leg Position. A restaged
  pet's leg becomes a halt at the restage point. In playerbots, `walk_toward` reads the bot's Leg
  Position once for its route, timing and `arrived` flag.
- Saves. `persist_entity`, Transfer's `freeze_live_entity` and logout save the stored position,
  which a Character's leg writes at every firing. A bot or a charging Character is saved at a
  point its leg drew at most one firing before, never at its leg's start.
- Landings. A Character's accepted client movement drops a leg that no longer moves it, after the
  plausibility score that forgives the report ending a server leg. A landed leg holds a Character
  only until its client reports, or for one firing at most.
- The stored cell. The advance pass writes a cell crossing in its first firing after the crossing:
  the stored cell is at most one firing old, 500 ms plus any delay of that firing. AOI Grants,
  `helpers::entities_near` and `area_candidates`, and the active-cell sweep read it. A leg never
  changes partition, so the stored map and Instance are always current.
- Re-planned legs. A walk home plans a leg one firing long at every firing, and a chase or a
  ranged caster plans a new leg whenever its victim moves off the current one. Each new leg writes
  its start, so the saving is in legs that outlive a firing: wanders, script moves and paths.
- Charge fidelity is a separate change: the vmangos swing delay, arming the attack at landing for
  the selected target, and swing timers that survive a re-arm of the same target.

Step 5 settled the points that the review of step 4 left:

- Re-plans. A straight leg's heading comes from the leg (`LegInFlight::drawn_heading`), so
  `world::position`, a landing, a halt and a stop face along it without the stored `orientation`.
  `leg::start` writes no unit row when a creature replaces a leg in flight and only its pose and
  move time would change, in the same cell. A stop or a halt that ends a leg in flight stamps the
  move time, because the back-off reads it to wait 2 s after a creature stops; a re-plan that wrote
  nothing has left it at the last stored leg start. A leg that sets `leg_ends_ms` still writes.
  The benchmark gained a `chase` phase to measure this (§2). There it cut `tick_creatures`
  unit-row writes about 7% (14.7 to 13.6 per firing), with no busy-time change beyond the spread:
  most chase writes are landings and turns to face, because the chased Character's stored
  position moves about once a second, so a chaser often reaches it before it re-plans.
- The due table. A private `game_creature_leg_due` row per leg, indexed by due time, let the pass
  read only the legs due to enter a cell, land or check their path (#1494, held as a draft). The
  unit cost benchmark (§2) with steps 5A, 5B and 5C together showed no `tick_creatures` busy-time
  change beyond the spread of identical runs (wander +6.1% against a 13.7% spread). Its wanderers
  keep about 45 legs in flight, so the scan it removed was about 350 rows a second, while
  `leg_of`, no longer able to skip a still unit, made about 4,100 more index seeks a second
  (+6.4%) and each leg added three due-row writes. It also obliged every source that holds a unit
  mid-leg to make the leg due. It is held until a benchmark with hundreds of long legs in flight
  shows a gain.
- `LegsInScope` and the obstruction lookback stay as step 4 left them: the pass reads every leg in
  scope, and a path is checked from the point it drew one firing ago.

## 5. Modifiers folded on write

`recompute_sheet` already folds crit, attack power and the damage range at the `AuraProjections`
seam (`spell/tables.rs:765`), but only for Characters and only for the wire. Combat folds the same
values again on every swing: `combat_field_bonus`, `effective_stat`, `school_crit` and
`WeaponDamageTaken::of` each scan the unit's Auras. When this record was accepted,
`equipped_stat_bonus` walked every Item the unit owns, bags and bank included, and found each
Item's template before it checked the slot (`items/ops.rs:725`); step 5 (#1493) made that walk a
seek over the equipment slots, but each fold that needs an equipped stat still walks them again.

**Decision 5a.** Filter by equipped slot before the template lookup, and give `game_item_instance`
a `by_owner_slot (owner_guid, slot)` index. `item_in_slot` becomes a point seek and the equipped
walk a range seek over slots 0 to 18. `by_owner_guid` stays, because Packages read it.

**Decision 5b.** Keep a Stat Projection: a private `game_stat_projection` row per unit, Characters
and creatures, that combat reads instead of scanning Auras and Items.

| Part | Values | Fold it replaces |
| --- | --- | --- |
| Stats | Effective strength, agility, stamina, intellect, spirit, and the sheet bonuses | `effective_stat`, `sheet_stat_bonus` |
| Melee | Attack power base, modifiers and multiplier; damage range and weapon skill per hand; crit; hit; whether an off-hand weapon is held | `base_melee_attack_power`, `combat_field_bonus`, `swing_range_ctx`, `effective_weapon_skill`, `effective_crit_bp`, `equipped_stat_bonus` |
| Ranged | Attack power, modifiers and multiplier; damage range with fractions; crit; weapon skill; school | `ranged_values`, `effective_ranged_crit_bp`, `ranged_school` |
| Defense | Dodge, parry and block chance; block value; defense skill; armor; resistances | `defense_chances`, `effective_block_value`, `effective_armor`, `resistance_values` |
| Schools | Crit, damage done and damage taken, per school | `school_crit`, `damage_fields`, `WeaponDamageTaken::of` |
| Movement | Run and swim speed, held in place, disarmed | `modifiers::speed`, the `A_DISARM` check |

What stays folded on read:

- Spell modifiers, which `spell_mod` selects by the cast spell's family flags.
- Anything that depends on the target: its creature type, level, immunity and defense, and facing.
- Per-swing conditions: a queued strike, an Aura that fits one weapon class when the hand that
  swings decides it, procs and Extra Attacks.
- Power regeneration, because `power_regen_rate` skips an Aura that is past expiry before the
  sweep removes it.

Staleness:

- One builder writes the row. It runs from `AuraProjections::refresh`, which gains a `stats` flag
  that `AuraProjections::of` sets for each kind the row reads and that replaces `sheet`. It also
  runs from `items::equip::changed`, which every `ItemInstance` write reaches, and from the 16
  other `recompute_sheet` call sites and creature spawn. A read that finds no row builds it.
- An Architecture Test allows the fold functions only in the builder and in the folds that stay
  on read, so a new reader cannot go around the row.
- A debug reducer `debug_audit_stat_projection(map_id, instance_id)` compares each row with a fresh
  build and returns the differences. The durable tests that change stats call it at their end.

The `sheet_*` columns become the Character part of the row and retire as in §3. `native/view.rs`
reads the row, and the sheet VALUES Relay moves to the builder, so a movement write no longer
compares sheet values.

Step 6 measured the folds before building the projection (`main` at `a9328591b`, results
`native-host/results/unit-cost/2026-12-02-a9328591b-*.json`):

- In the `combat` phase, `tick_melee` CPU per firing is 1.62 and 1.55 ms without `--outfit` and
  5.45 and 4.49 ms with it (spread between identical runs 4% and 18%): 3.4 ms more per firing,
  +214%. Rows scanned rise by 41,700 a second. `tick_creatures` rose 21% and 4% in the two pairs,
  within its own spread.
- A throwaway reducer on a scratch branch ran the swing-input folds (`swing_range_ctx`,
  `attack_table_for`, `WeaponDamageTaken::of`, `effective_armor`, `defender_block_value`) 200
  times per call. One pass costs 442 µs with an outfitted Character attacking its creature and
  718 µs with the creature attacking the Character, against 55 µs for units without the outfit.
  With Items and no Auras a pass costs 334 and 587 µs; with Auras and no Items, 149 and 144 µs. At
  about 2 swings per `tick_melee` firing, the swing-input folds alone are about 1.2 ms of each
  outfitted firing. That swing count halved the combat events a second on the assumption of two
  events per swing; the span count after 6a found one event per swing and about 4.1 swings per
  firing (41.6 events a second over about 10 firings), which doubles the 1.2 ms.
- Counted on the scratch branch for one white swing by an outfitted Character (one Character's
  swing, not an average over both sides): 43 Aura scans,
  about 19 equipped-Item seeks and 9 `equipped_stat_bonus` calls, each of which looks up the
  template, temporary enchantment, enchantments and random property of all 17 Items. The
  projection would remove 22 of the Aura scans and all the Item reads; the rest stays folded on
  read (Forms, crowd control, swing speed, weapon-class damage, procs, channels, immunity, stealth,
  absorbs and seals). A creature's swing at that Character counts 35 Aura scans (19 removed), and a
  critting Fireball 20 (9 removed) and 3 Item seeks (all removed).

**Decision 5b, narrowed (step 6).** The measurement shows the folds worth taking, but not as one
row. With `--outfit`, `tick_melee` CPU per firing in the `combat` phase rises 214%, and Items
carry about three quarters of a fold pass (above). A white swing walks the equipped Items about 9
times, and each walk reads the template, temporary enchantment, two enchantments and random
property of all 17 Items: about 765 reads per swing. Step 6 therefore goes in three gated parts:

- **6a, equipped-stat summary.** A swing or a cast reads a unit's equipped Items once, and every
  fold takes its stat, armor, resistance, weapon and enchantment values from that one summary.
  Values stay bit for bit what the folds compute today.
- **6b, an Aura read cache**, one Aura read per unit per pass. Held until a `--outfit` measurement
  after 6a shows the remaining folds among the three largest costs. The gate was met (below).
- **The Stat Projection row**, its builder, staleness hooks, audit reducer and Architecture Test,
  and the `sheet_*` retirement. Held until a `--outfit` measurement after 6b shows the remaining
  folds among the three largest costs. Withdrawn on cost against benefit (below); no breakdown
  was taken after 6b, and the gate is probably met.

**Why combat folds on read and keeps no stored totals (decided 2026-12-02).** vmangos keeps running
totals: an equip, an enchantment or an Aura adds or subtracts its amount (`HandleStatModifier`),
the dependent values are recomputed into the unit's fields, and a swing reads those fields. This
record first proposed the same shape as a row rebuilt from source. The measurement above decides
against it for now:

- **The cost is repetition, not folding.** Items add about 280 µs to a fold pass (334 µs against
  55 µs) because a swing walks them about 9 times. One walk per swing leaves about a ninth of
  that, some 30 µs, so a stored row could save at most that much more of a 442 µs pass. Both
  figures are divided out of the table above, not measured; the `--outfit` run after 6a measures
  them.
- **A stored row is no better on Auras.** It removes 22 of a swing's 43 Aura scans. The other 21
  read what cannot be stored (Forms, crowd control, procs, absorbs). One Aura read per unit (6b)
  serves all 43.
- **A stored row pays at every change.** Each Aura applied, removed or restacked and each
  equipment change would rebuild the row and write it. How often a unit's Auras change in a fight
  against how often it is swung at was not measured.
- **A missed rebuild would change outcomes.** `recompute_sheet` already folds on change at 19 call
  sites, because the client must be sent the Character's sheet values. A call site missed there
  shows a stale sheet. If combat read stored totals, the same miss would change hit chances and
  damage until the next rebuild. vmangos's add and subtract pairs drift for good when one side is
  missed; a rebuild from source does not drift, but it can still be late. A fold on read cannot be
  either.
- **The effect is the same.** What a player can observe is that a swing uses the stats its unit has
  at that moment. A fold on read gives that by construction.

The sheet values stay stored, since they are what the client is sent, and they come from the same
folds as combat.

**How 6a and 6b read each unit once.** A *pass* is one run of `tick_melee`, `tick_creatures`,
`resolve_loaded_cast`, `fire_spell_impact`, `recompute_sheet` or `recompute_vitals`, or the placing
of one creature at a Shard start (`place_all`); passes open only at those seven entries, and one
opened inside another shares its maps (`pass.rs`).
`tick_creatures` joined with the unit-row memo of §11. Inside a pass the first fold
that needs a unit's equipped Items reads them into a *summary*: the Items with their templates and
enchantment effects (`items/equipped.rs`). The first fold that needs a unit's Auras reads its
`game_aura` rows once with `by_target`, and every later fold in the pass filters those rows in
memory. The rows are kept as rows, in the order `by_target` yields them; nothing derived from them
is kept. These are memos, a smaller form of the risk this section turns down for a stored row, so
they have three guards:

- They exist only inside a pass. The outermost entry starts them empty, and an entry that finds
  maps from another reducer call's timestamp discards them.
- Every write to `game_item_instance` or `game_temporary_enchantment` drops the summary of the
  Item's owner, and every `game_aura` write (`insert_from_item`, `update`, `delete_row` in
  `spell/tables.rs`) drops the held rows of the Aura's target, in the same call as the write and
  before anything reads them again. Tripwires hold the writes to those functions and pin the
  tables the memos read.
- In conformance fixture builds each memo read is compared with the rows as they are at that
  moment, row for row and in order for Auras, and a difference traps.

The held rows cost memory for as long as a pass lasts: about 128 bytes an Aura row, and a summary
holds an Item row and a template row for each equipped Item; WASM memory never shrinks. Regeneration in `tick_melee` reads every due Character, so
it drops each Character's summary and rows once its own folds are done; at 1,000 Characters under
32 Auras, keeping them would hold about 4 MB of Aura rows until the firing ended.

What a fold reads with the Aura rows stays read on each fold: the spell and effect definitions,
holder state kept in other tables, and expiry against the clock (`power_regen_rate` skips an Aura
past expiry before the sweep removes it). Scans by caster, slot or spell across units are not held.
A held read returns the same rows in the same order as a scan would at that moment: the host
materializes an index scan when it starts, so a scan is already a snapshot, and any write to the
unit's rows drops the held copy. Neither memo is passed as a value because the folds sit under
spell effect handlers and proc paths: 19 call sites read the equipped Items, under 34 calls of the
stat, armor, resistance, swing range and skill folds, and 84 call sites read Auras through
`auras_on`. Each would take a new parameter.

**Where an outfitted firing goes after 6a** (measured 2026-12-02 at `82dec67e`). A scratch build
timed each section of `tick_melee` with host stopwatch spans in the benchmark's combat phase (40
pairs, about 205 firings). The spans add cost unevenly: the sections sum to about 1.5 times the
untimed firing. So each section is given as a share, converted on the untimed 2.56 ms (plain
1.38 ms), and good to about ±30%. Two cross-checks hold: the swing-input share is about 190 µs a
swing against a separately timed fold pass of 193 to 251 µs, and 8 unit-row writes a firing at a
separately timed 18 to 30 µs each give 145 to 240 µs against 180 µs from the spans.

| Cost centre | Outfitted | Plain |
| --- | ---: | ---: |
| Swing-input folds, attack table and roll | 31% | 11% |
| Regeneration | 14% | 5% |
| Damage application | 12% | 17% |
| Leash pass | 10% | 22% |
| Aggro pass | 7% | 5% |
| Swing check before a swing | 7% | 6% |
| Unit-row writes, all sections | 5% | 9% |
| Off-hand check | 3.5% | 2.6% |
| Combat event row | 3.3% | 6.4% |
| Scheduling the next swing | 2.6% | 2.4% |
| Evading inactive grids | 2.2% | 4.4% |
| Procs, damage fold, stamp and combat entry, due scan | 5.6% | 8.1% |

**The leash pass after #1515.** Skipping a Character's attack by its guid before any read cut the
pass from 239 to 183 µs a plain firing (18% to 15%) and from 240 to 201 µs outfitted (13% to 10%).
A due time per melee row ("check when an input changed or the pursuit deadline passed") would give
today's result firing for firing, and would save most of the remaining 0.18 ms of a 1.3 ms plain
firing in a steady fight and nothing in a chase. It was considered and declined (2026-12-03): it
needs a new table, a clear in `WorldEntity::update` on every pose change (an extra write per
Character movement sample for each creature on that Character, in the path this record has been
making cheaper), and a missed clear delays an evade.

After 6a a swing made 41.5 Aura scans, each over the attacker's or the target's rows. A scan costs
0.39 µs with no Aura, 2.55 µs with 5, 6.70 µs with 20 and 13.2 µs with 48. That puts the Aura scans
at 17 to 33% of an outfitted firing, inside its two largest sections, so the 6b gate was met.

**After 6b** (measured 2026-12-02; the baseline is `82dec67e` with the lazy audit this step also
fixed, results `native-host/results/unit-cost/2026-12-02-*-lazy-audit-*.json` and
`-aura-read-once-*.json`):

- Aura scans per white swing, averaged over both sides' swings, fall from 41.5 to 3.7: one held
  read per unit per pass, and `channel_auras`, which scans by caster. A critting Fireball falls
  from 20 to 3 (one accepted cast per build, the cast reducer only). With a charged proc on every
  hit and an absorb shield, a swing writes 1.1 Auras and scans 7.4 times, against 43.9 before
  (counted, not timed).
- One fold pass costs 94 to 114 µs, against 189 to 204 µs (two runs each).
- `tick_melee` CPU per firing in the `combat` phase falls from 2.61 and 2.69 ms to 1.94 and
  1.93 ms with `--outfit` (−27%, two runs each), and from 3.23 to 2.07 ms with `--raid`, 32 buffs
  on each Character and 16 debuffs on its creature (−36%, one run per build).

**The Stat Projection row is withdrawn (maintainer's decision, 2026-12-02).** No cost breakdown was
taken after 6b, and the folds are probably still among the three largest costs, so the gate is
probably met. The row is withdrawn all the same, on cost against benefit:

- *What the folds still cost.* About 4.1 swings a firing times a fold pass of 94 to 114 µs is
  about 0.43 ms, some 22% of a 1.93 ms outfitted firing. After 6a, regeneration took at most
  0.36 ms, damage application 0.31 ms and the leash pass 0.26 ms.
- *What a row could remove.* A plain fold pass costs about 21 µs (27 to 31 µs before 6b), so about
  80 µs of an outfitted pass is the outfit's folds. A row removes only the part that reads
  storable values: Forms, crowd control, procs, absorbs and swing-specific Auras stay folded, as
  they read 21 of 43 Aura scans before 6a. At most 80 µs × 4.1 ≈ 0.33 ms a firing, and likely about
  half of that.
- *What a row costs.* A rebuild and a row write at every Aura and equipment change, from about 20
  call sites (the 19 `recompute_sheet` sites and creature spawn), and outcomes that change when one
  is missed, where a missed sheet recompute today shows a stale sheet.
- *The plain figure.* The 1.4 ms plain firing was measured before 6b; the plain fold pass has since
  fallen from 27 to 31 µs to 21 µs.

The decision reopens if a `--outfit` or `--raid` measurement shows the folds' storable part above
0.5 ms a firing, or as the largest cost of a firing, or if Aura and equipment changes are measured
to be rare against swings in a realistic fight. The `sheet_*` columns stay as they are, folded from
the same reads as combat.

## 6. Aura Holder as a table

The Aura Holder exists everywhere except the schema. Each `game_aura` effect row (131 bytes) copies
the holder's 20 columns and 77 bytes: caster, spell, slot, level, flags, times, stacks, channel
target, combat entry and the 10 Proc columns. `holder_profile` merges charges and cooldown with
`max()` (`holder_profile` in `spell/proc.rs`). The Aura Relay runs once per effect row write that
changes what a client sees, and each run reads every Aura on the unit and broadcasts the unit's full
Aura VALUES when the row has a visible slot (`changed` in `native/aura.rs`).

**Decision 6.** Reject the holder table now, and batch the Relay instead.

- `game_aura` is a promised accessor that Packages read by effect kind, and their tests query its
  columns by SQL. A holder table either changes what a row means, or retires 20 columns in place.
- Character Transfer carries `game_aura` rows as BSATN in its hot manifest
  (`transfer/transport.rs:14`). A new layout needs a row-format suffix, as Item rows have, and every
  World Shard on the new Module.
- The interim removes the repeated Relay runs without a schema change. In one Aura Relay Scope,
  such as one cast's whole effect loop across every target, one proc pass, one `shed_auras` call
  or one Aura tick, the Aura writers record each changed unit. At the end of the outermost scope
  the Relay sends one Aura VALUES per unit. Projections stay per write in a cast, because a later
  effect can read what an earlier one projected. `shed_auras` already batches them.
- Reopen when the benchmark shows the reducers that write Auras among the three largest by busy
  time, or when Transfer's Aura rows change for another reason.

## 7. Coalesced writes

**Decision 7.** Reject a dirty-unit set per reducer that is flushed at the end.

- SpacetimeDB 2.14 gives a Module no hook at the end of a reducer. Each of about 440 non-debug
  reducers would need a wrapper, and a state that one of them does not flush leaks into the next
  call on the same instance.
- Code reads its own writes back from the table, and its comments say so: "Ending a cast can
  rewrite the entity row" (`world.rs` `relocate`), "After the entity write, which the damage and
  its reactions would otherwise overwrite" and "Dismount after the entity write" (`world.rs`
  `apply_movement_update`), "Re-read before stamping" (`combat/swing.rs`). A cache would have to
  sit under all 534 lines that call `game_world_entity()`.
- Hooks would run at the flush. A grant's CREATE must come before the packets delivered through
  it ([architecture](../architecture.md#native-host-migration)), so AOI cannot wait for the end.
- With narrow rows a write costs 70 to 104 bytes, so coalescing gains little. Where one path writes
  a unit twice, merge the writes in that path, such as the attacker's rage and combat timer in one
  swing.

## 8. Contracts

| Contract | What it says | Effect |
| --- | --- | --- |
| [Package API](../package-api.md) | The `game_world_entity`, `game_aura` and `game_item_instance` accessors keep their names. Row layouts are not promised. Version 5 was a draft at the time of this review | The Official Packages read about 30 `WorldEntity` columns (`x` 286 times, `health` 82), write it through `WorldEntity::update` in fixtures, and read `game_item_instance().by_owner_guid()`. §3 and §4 need a same-named `LyraCoreProject/packages` branch, which CI pairs (`scripts/packages-ref`), and a note in version 5 |
| [Character Transfer](../character-transfer.md) | The live unit leaves the world before a Transfer. `game_aura` is a hot manifest table | `game_world_entity` and the new tables do not travel. Only a holder table (§6) would touch Transfer |
| Public tables | `game_world_entity`, `game_aura`, `game_creature_spline` and `game_item_instance` are public | The Native Host subscribes only to `game_native_cipher`, `game_native_packet` and `game_native_motion_permit` (`native-host/src/feed.rs:803`). Durable tests, the native check and conformance support name `game_world_entity` 1,206 times in 177 files, mostly in SQL |
| [Danger zones](../danger-zones.md) | Additive migrations, defaults that are valid values, repair after every publish | Below |

Migration per kind of step, from the 2.14 auto-migration planner (`spacetimedb-schema`
`auto_migrate.rs`):

| Step kind | Planner step | Live rows | World Sessions |
| --- | --- | --- | --- |
| Code only (§10 steps 1 to 4) | None | Unchanged | Kept. Development reload works |
| Index added or removed | `AddIndex`, `RemoveIndex` | The publish builds a new index over existing rows | Kept |
| New table | `AddTable` | Empty until `debug_repair_after_publish` builds the rows. The Operator calls it before the native listeners open, as `debug_backfill_cell_ids` | Kept |
| Column accessor renamed | `ChangeColumnAccessorName` | Values kept, frozen from then on | Kept |
| Column END-appended | `AddColumns` | Defaulted | All disconnected. No step here does this |
| Table removed | `RemoveTable` | Allowed only for an empty table | All disconnected. No step here does this |

## 9. Costs and counts

Counted from the code, not measured, except the Aura scans and Item walks, which step 6 counted on
a scratch branch. "Unit row" is `game_world_entity`. Bytes are the logged row
payloads: an update logs the old and the new row. Index entries are changed at commit.

| Case | Count | Today | After step | After |
| --- | --- | ---: | --- | ---: |
| Idle creature in an active cell, per 500 ms | Unit-row reads | ≥ 5: 4 by the sweep, one per firing, and ≥ 1 in its own firing | 7 (pose) | 4 pose and ≥ 1 unit row |
| | Bytes decoded | ≥ 2,035 | 7 | ≥ 615 |
| | Writes | 0 | | 0 |
| Walking creature out of combat, straight leg, per 500 ms | Unit-row reads | 10 | 4, 5 | 5 (the sweep's 4 and a gone check), then 4 and 1 at a due event |
| | Spline reads | 6 | 4, 5 | 4 (the scan), then 1 at a due event |
| | Writes in the transaction | 2 (step and restore) | 4 | 0.025: one per cell crossing or landing |
| | Committed writes | 0.25 (one per 4 yd at 2.5 yd/s) | 4 | 0.025 (a 50 yd cell every 20 s) |
| | Bytes logged | 204 | 4, 7 | 20, then 3 |
| White hit by a Character warrior on a creature, no Aura breaks | Unit-row reads | ≥ 15 counted | | Unchanged in number, narrower after 7 and 8 |
| | Aura scans | 43 counted at step 6 for one Character's swing | 6 | 3.7 averaged over both sides' swings: one held read per unit per pass, and the scan by caster |
| | Item walks | About 9 counted at step 6 | 1, 5, 6 | One per unit per pass |
| | Writes | 2, and 2 more at most every 3 s | 8 | 2 vitals writes, and 2 unit-row writes at most every 3 s |
| | Bytes logged | 1,628, and 1,628 every 3 s | 8 | 140, and 1,628 every 3 s |
| | Index entries | 48, and 48 every 3 s | 5, 8 | 36, then 8, and 36 every 3 s |
| Character movement sample that persists | Unit-row reads | 3 (`native/world.rs:384`, `world/simulation.rs:73`, `native/motion_permit.rs:45`) | 7 | 2 unit rows and 3 pose rows, unless the readers pass rows along |
| | Writes | 1 | 7 | 1 pose write |
| | Bytes logged | 814 | 7 | 104 |
| | Index entries | 24 | 5, 7 | 18, then 4 |
| | Hooks | AOI, and visibility with 20 sheet compares | 7 | AOI only |

The review counted 13 unit-row reads for an idle creature per 500 ms. The 4 reads by the sweep are
confirmed: each firing reads every entity in every active cell and only then keeps its quarter.
The gate measurement after step 6 recounted the rest: 2,800 unit-row reads a firing for 840 units,
3.3 a unit a firing and 13 per 500 ms (§3). Step 7 is held (§3), so the "After" column for it
describes a design, not a plan.

## 10. Steps

This table records the original implementation sequence and checks. Steps 1 to 4 changed no schema.

| # | Change | Files | Tests | Upgrade |
| --- | --- | --- | --- | --- |
| 0 | The §2 benchmark and its baseline | `native-host/unit_bench.py`, `native-host/test_unit_bench.py`, `native-host/results/unit-cost/` | Its unit test in CI | None |
| 1 | Equipped-slot filter before the template lookup | `module/src/items/ops.rs` | `random_property_stats`, `temporary_enchantment`, `combat_durability`, `weapon_proficiency` | Publish, repair |
| 2 | Aura Relay batched per unit per scope (§6) | `module/src/native/aura.rs`, `module/src/spell/tables.rs`, `module/src/spell/cast/resolve.rs`, `module/src/spell/cast/impact.rs`, `module/src/spell/proc.rs`, `module/src/spell/scheduler.rs`, `module/src/spell/control.rs`, `module/src/spell/spell_modifier.rs`, `module/src/ghost.rs`, `module/src/creatures/hunter_pet_aura.rs`, `module/src/talent.rs`, `module/src/character.rs`, `module/src/form/mod.rs`, `module/src/items/equip.rs`, `crates/lyracore-source-scan/src/tripwires.rs` | `native_conformance`, `aura_tick`, `aura_charges`, `party_area_auras`, `forms`, `mount`, the native check | Publish, repair |
| 3 | `world::position` and its callers; the Package `actor` operation (§4) | `module/src/world/`, the §4 callers, `docs/package-api.md` | `melee_reach`, `creature_reaction`, `creature_assistance`, `instant_area_spell_targets`, `white_melee`; paired Packages branch | Publish, repair |
| 4 | The advance pass stops stepping and restoring | `module/src/creatures/cycle/ctx.rs`, `module/src/creatures/cycle/mod.rs`, `module/src/creatures/tick/mod.rs`, `module/src/creatures/leg.rs` | `creature_advance_persist` rewritten for leg start, crossing and landing; `creature_path_renewal`, `encounter_move`, `creature_death_stop`, `aoi`, the native check | Publish, repair |
| 5 | Drop four unit-row indexes (5A); add `by_owner_slot` (5B); a straight leg's heading from the leg, and no unit-row write for a re-plan within one cell (5C). `game_creature_leg_due` was measured and not adopted (§4) | `module/src/world.rs`, `module/src/helpers.rs`, `module/src/creatures/tick/mod.rs`, `module/src/items/tables.rs`, `module/src/items/ops.rs`, `module/src/creatures/leg.rs`, `module/src/creatures/cycle/`, `docs/schema.md`, `docs/danger-zones.md` | `aoi`, `instant_area_spell_targets`, `selected_unit_spell_targets`, `full_world_population`, `additive_upgrade`, the Item targets, `creature_advance_persist`, `creature_path_renewal`, `creature_chase_replan` | 5A and 5B: planned update, index changes only. 5C: code only |
| 6 | Measure the folds with `--outfit` (§2, §5); 6a: one equipped-stat summary per unit per pass (#1504); 6b: one Aura read per unit per pass, and `--raid` in the benchmark. The Stat Projection row and the `sheet_*` retirement are withdrawn (§5) | `native-host/unit_bench.py`; `module/src/pass.rs`, `module/src/items/`, `module/src/spell/tables.rs`, the pass entries in `module/src/combat/` and `module/src/spell/` | `white_melee`, `weapon_strike`, `weapon_proficiency`, `random_property_stats`, `combat_durability`, `melee_strike_block`, `temporary_enchantment`, `aura_tick`, `aura_charges`, `party_area_auras`, `forms`, `spell_hit_table`, `spell_roll_inputs`; Tier 1 `white_melee_outcomes` and `spell_direct_damage_outcomes` | Code only |
| 7 | `game_unit_pose`. Held (§3, 2026-12-03): reopens when the sweep's `by_cell` reads are among the three largest costs of an idle or wandering firing, after `tick_creatures` reads each creature's row once | `module/src/world.rs`, `module/src/world/`, `module/src/aoi.rs`, every pose reader, durable-test SQL | The durable suite, the native check, `additive_upgrade`, the Package tests | Planned update. Repair builds the rows before the listeners open. Paired Packages branch |
| 8 | `game_unit_vitals`. Withdrawn (§3, 2026-12-03) | `module/src/world.rs`, `module/src/combat/`, `module/src/combat/regeneration.rs`, `module/src/combat/energy.rs`, every vitals reader, durable-test SQL | As step 7, and `character_regeneration`, `energy_regen` | As step 7 |

A separate pull request already makes the melee tick work only when a swing is due. These steps
leave that design alone.

## 11. One unit row per creature per firing

The gate measurement after step 6 found `tick_creatures` at 73 to 98% of all busy time, 6.6 ms a
firing with nothing to write, and 2,800 unit-row reads a firing for 840 units: the sweep's `by_cell`
scan (840), and the same awake creature's row read again by its EventAI intent, idle movement,
definition, facing, EventAI actor, follow target and senses (about 1,900). One read by guid costs
1.25 to 1.46 µs (a timed scratch reducer, 0 and 200 reads a call), so those repeats were 2.4 to
2.8 ms of a firing.

**Decision 11.** The creature cycle reads each unit row once per firing, through the pass of §5.
`tick_creatures` opens a pass. The sweep holds the row of each creature it wakes that the
firing's slice owns, and the reads
that repeated (`eventai::movement::intent` and `facing`, `composed_definition`, the EventAI actors
and fights, and `CtxWorld`'s idle creatures, follow target, senses and engagements) take
`pass::unit`, which returns the held row or reads and holds it. A row is passed only where the
cycle already carries it; the repeated reads sit behind functions keyed by guid that the cycle's
trait and other modules share, so passing rows would change those signatures across
`creatures/`.

**Native rules (2026-12-29).** The memo of unit rows, its clears and its audit are gone. The live
store of the bindings hands out the stored row without a copy, so `pass::unit` is one lookup, and
a reader sees each write at once. The points below about unit rows describe the WASM build of 0.1.
The Aura rows and the equipped summaries of the pass work as before.

- *Writes.* `WorldEntity::insert`, `update` and `delete` in `world/simulation.rs` are the only
  writers of `game_world_entity`. The native-delivery tripwire holds every Module write there, and
  CI runs the tripwires again once the Packages are linked, so a Package write is held there too;
  the Packages use these three methods (the playerbots brain updates the rows it moves). Each
  drops the unit's held row in the same call as its write. A creature's own steps write its row (a leg start, a cell crossing, a landing, a
  halt, regeneration, a target change, facing), so a later step of the same firing reads the
  written row. A row a step holds in a local across a later write behaves as before.
- *Other units.* The follow target, an engagement's attacker and victim, and a threat source are
  read through the same held copy, keyed by their own guid, so a write to any of them (damage from
  another creature's swing, an assist, a moved follow target) drops it.
- *Audit.* In conformance fixture builds every held read is compared with a fresh read, byte for
  byte, and traps; `debug_audit_missing_unit_clear` shows the trap for `update` and `delete`. An
  `insert` cannot leave a stale row, because a pass never holds a guid it did not find: a miss is
  not remembered, so a summon or a respawn later in the firing is read.
- *The other memos.* The pass now spans the whole firing, so the Aura rows and equipped summaries
  of §5 are also held across regeneration, combat drop, maintenance and the Package passes, where
  each `recompute_sheet` or `recompute_vitals` used to open its own short pass. Their clears and
  audit are unchanged. What a firing holds is bounded by the units it reads: the slice's creature
  rows (about 200 here, a few hundred bytes each), their Aura rows, and the summaries and Aura
  rows of the units whose stats it folds; all of it goes when the firing ends.
- *What the tests show.* The equivalence is structural: every held read returns the bytes a fresh
  read would return at that moment, and the conformance builds the durable targets run check it on
  every held read. The 22 durable targets show that no held read differed on the paths they
  exercise. No golden trace moves a creature on its own, so a creature acting one firing later on
  an untested path would go unnoticed. A determinism check would run one scripted creature
  scenario on both builds from the same clock and seed and compare every creature's row and leg
  at each firing; it needs a fixture clock that drives `tick_creatures` firing by firing in a
  durable test and the baseline Module published beside the current one. It is not built.

**Result** (2026-12-03, #1515's head `67d508067` against this step; plain, `--repeat 2`):

| Phase | Unit-row reads a firing | `tick_creatures` CPU ms a firing, two runs each |
| --- | --- | --- |
| `idle` | 2,800 → 900 | 7.03, 6.60 → 4.32, 5.85 |
| `wander` | 2,867 → 949 | 7.65, 7.21 → 5.01, 5.74 |
| `motion` | 2,800 → 900 | 6.92, 6.69 → 4.50, 4.56 |
| `combat` | 3,203 → 1,117 | 7.75, 7.18 → 4.93, 4.77 |
| `chase` | 3,429 → 1,325 | 8.21, 7.76 → 5.68, 5.26 |

With `--outfit` the same phases fall from 6.85 and 7.06 to 4.65 and 4.58 ms (`idle`), from 7.53 and
7.82 to 5.08 and 4.96 ms (`combat`) and from 7.66 and 8.26 to 5.78 and 5.52 ms (`chase`). Between
identical runs the reducer moved by up to 8% before and up to 35% after (one `idle` window of the
second plain run after); the change in the mean is 25 to 36% in every phase and both outfits, and
the read counts say where it comes from.

The sweep first held every creature it woke, about 840 a firing, of which about 630 belong to other
slices. Holding only the slice's own (about 210) leaves the reads at 900 a firing while idle and
adds 30 to 35 in combat and chase, where other slices' units are read on first use; the sweep step
falls by 0.09 to 0.14 ms. One plain run of that build: 4.17 ms a firing `idle`, 4.65 `combat`,
5.19 `chase` (`2026-12-03-creature-row-once-owned-run1.json`).

**What it says about the pose gate.** Of the 900 reads left in an idle firing, 840 are the sweep's.
A scratch build with the cycle's step timers on puts the sweep at 1.4 ms of the 5.0 ms its steps
take while idle, second after the idle-movement step (1.8 ms) and ahead of EventAI (0.9 ms). The
sweep's `by_cell` reads are now among the three largest costs of an idle firing, so the gate that
holds `game_unit_pose` (§3) is met. A pose table is one way to make those reads cheaper. Holding
the awake set between firings is another, but it depends on more than cell changes: on time (a
package-controlled Character counts as an idle bot 30 s after its `last_move_ms`, with its consent
row), on `game_creature_ai_state.active_object`, on map and Instance changes, and on
`active_cell_radius`, which comes from the templates' aggro ranges and so changes at a reimport.
Kept in a table, it is a schema change; kept in a static, it survives an `Err` that rolls back the
writes it was derived from. Neither is chosen here.

## Checked claims

The review that prompted this record made these claims at `2c9b89ade`.

| Claim | Result |
| --- | --- |
| 91 columns, about 407 bytes, 11 secondary indexes | Confirmed |
| `by_map` is a prefix of `by_grid` | Confirmed. Also, `by_grid` and `by_cell` have the same key |
| `by_cell_entry` has no reader | Corrected. None in `module/src`; the playerbots Package reads it in `quest_loop.rs` `search_entities` |
| The `by_cell` comment names a subscription the Host no longer makes | Confirmed. `docs/schema.md` names SpacetimeDB 2.7.1 for it. `by_cell` still serves `aoi.rs:291` |
| About 70 `guid().update` sites | Corrected. All writes go through `WorldEntity::update`. A grep finds 230 `.update(ctx)` calls across nine row types and cannot separate them |
| 526 access sites | Confirmed: 534 lines name `game_world_entity()` in `module/src` |
| `WorldEntity::update` reads the old row and runs both hooks on every write | Confirmed |
| A melee swing writes the attacker and the target two or three times each | Corrected. A landed white hit writes the target once and a rage user once. `enter_combat` adds one write per unit at most every 3 s, and `arm_react` one on a dodge |
| A movement sample reads the entity three times and writes it | Confirmed. It writes only when the sample persists |
| `settle_advances` steps and restores, and the restore leaves no log entry | Confirmed in the 2.14 datastore: an update equal to the committed row is an undelete |
| `legs_in_flight` scans every spline each firing | Confirmed |
| An idle creature costs about 13 unit-row decodes per 500 ms | Not recounted. The sweep's 4 are confirmed |
| Behaviour state is spread over many rows | Confirmed by reading. No count made |
| The folds scan Auras, and `equipped_stat_bonus` walks every owned Item | Confirmed |
| 35 to 45 Aura scans and about 10 Item walks per white swing | Not recounted |
| `recompute_sheet` computes crit, attack power and damage range, read only by the wire view | Confirmed. Characters only |
| Holder state is copied onto each effect row, merged with `max()`, relayed per row | Confirmed |
| Nothing measures this | Confirmed |
