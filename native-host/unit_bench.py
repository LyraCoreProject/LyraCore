#!/usr/bin/env python3
"""Measures reducer time, writes, commit log growth and Host CPU by phase (ADR 0012 section 2).
Checks database reads in a crowd and in individual reducer calls against read-limits.json."""
import argparse
import asyncio
from collections import Counter
from datetime import date, datetime, timezone
import hashlib
import json
import math
import os
from pathlib import Path
import platform
import re
import resource
import signal
import statistics
import struct
import subprocess
import sys
import tempfile
import time
from unittest.mock import patch

from headless import AUTH_CHALLENGE, KEY, auth_session
from host import MODULE, Host
from load import Client, character_name, keep_alive, usage
from operator_creatures import creature_fields

TRACKED_REDUCERS = ('tick_creatures', 'tick_melee', 'native_world_motion', 'native_world_receive')
DURATION = 'spacetime_reducer_plus_query_duration_sec'
CPU = 'spacetime_txn_cpu_time_sec'
WRITES = {
    'spacetime_num_rows_inserted_total': 'inserted',
    'spacetime_num_rows_deleted_total': 'deleted',
    'spacetime_num_index_rows_inserted_total': 'index_inserted',
    'spacetime_num_index_rows_deleted_total': 'index_deleted',
}
DATABASE_COUNTERS = {
    'spacetime_num_rows_scanned_total': 'rows_scanned',
    'spacetime_num_index_seeks_total': 'index_seeks',
    'spacetime_num_bytes_written_total': 'bytes_written',
}
ADR_METRICS = (DURATION, *WRITES, *DATABASE_COUNTERS)
PHASES = ('idle', 'wander', 'motion', 'combat', 'chase', 'idle_end')
# Per phase, the activity a window must show, as (table, reducer) inserts per second.
ACTIVITY = {
    'wander': ('game_creature_spline', 'tick_creatures'),
    'motion': ('game_world_entity', 'native_world_motion'),
    'combat': ('game_combat_event_live', 'tick_melee'),
    'chase': ('game_creature_spline', 'tick_creatures'),
}
NOTES = [
    'Firings are the count of spacetime_reducer_plus_query_duration_sec. spacetime_num_txns_total counts '
    'two transactions per committed firing (the write and the read that evaluates subscriptions), so it is not used.',
    'Duration runs from the start of the write transaction, so it includes the wait for the write lock and '
    'subscription evaluation. The Host queue before the transaction is not in it. Its buckets are the Prometheus '
    'defaults, 5 ms and up, so the p95 is a coarse bound.',
    'CPU per firing is the spacetime_txn_cpu_time_sec sum over firings. It adds the write and the read transaction '
    'and leaves out the lock wait.',
    'Busy ms/s is the duration sum per second. It ranks the largest costs.',
    'Rows and index entries are the counters SpacetimeDB derives at commit: index entries are row versions times '
    'the indexes of the table, and an update equal to the committed row counts nothing. They are not measured work.',
    'Rows count inserts plus deletes, so an update counts 2 rows.',
]
ROOT = Path(__file__).resolve().parent.parent
READ_LIMITS = Path(__file__).resolve().parent / 'read-limits.json'
# One crowd, because the reads of a move grow with the number of units around it.
# A Character runs there and back in one 10 s window, so every window holds the same moves.
READ_CHECK = {'characters': 80, 'creatures': 200, 'groups': 1, 'pairs': 1, 'warmup': 5, 'seconds': 30, 'repeat': 3,
              'speed': 7, 'run_length': 35}
RESULTS = ROOT / 'native-host/results/unit-cost'
HEALTH = 1_000_000
NEUTRAL_FACTION_TEMPLATE = 50909
STANDING_RESPAWN_SECS, WANDERING_RESPAWN_SECS = 300, 301
MOVEMENT_IDLE, MOVEMENT_RANDOM = 0, 1
SPAWN_BATCH = 256
# World opcodes: MSG_MOVE_START_FORWARD, MSG_MOVE_STOP, MSG_MOVE_SET_FACING, MSG_MOVE_HEARTBEAT, CMSG_ATTACKSTOP.
START_FORWARD, STOP, SET_FACING, HEARTBEAT, ATTACK_STOP = 0xb5, 0xb7, 0xda, 0xee, 0x142
MOVEFLAG_FORWARD = 0x1
FACING_CREATURE = math.pi / 2
# One client clock for every movement the benchmark sends; the Module drops a movement older than the last.
CLIENT_CLOCK = time.monotonic()

# A Prometheus text sample: name, optional {labels}, value. Label values escape \\, \" and \n.
SAMPLE = re.compile(r'^([A-Za-z_:][A-Za-z0-9_:]*)(?:\{(.*)\})?\s+(\S+)')
LABEL = re.compile(r'([A-Za-z_][A-Za-z0-9_]*)="((?:[^"\\]|\\.)*)"')
UNESCAPE = {'\\\\': '\\', '\\"': '"', '\\n': '\n'}


def parse_metrics(text):
    """Returns {(name, ((label, value), ...)): value} for every sample, labels sorted by name."""
    samples = {}
    for line in text.splitlines():
        match = SAMPLE.match(line)
        if not match or line.startswith('#'):
            continue
        name, labels, value = match.groups()
        pairs = tuple(sorted((key, re.sub(r'\\[\\"n]', lambda m: UNESCAPE[m[0]], raw))
                             for key, raw in LABEL.findall(labels or '')))
        samples[(name, pairs)] = float(value)
    return samples


def delta(before, after):
    return {key: value - before.get(key, 0.0) for key, value in after.items()}


def samples_of(samples, name, database, **labels):
    """Yields (labels dict, value) for `name` samples of `database` that carry every given label."""
    for (sample_name, pairs), value in samples.items():
        if sample_name != name:
            continue
        found = dict(pairs)
        if found.get('db', '').removeprefix('0x').lower() != database:
            continue
        if all(found.get(key) == wanted for key, wanted in labels.items()):
            yield found, value


def total(samples, name, database, **labels):
    return sum(value for _, value in samples_of(samples, name, database, **labels))


def p95_bound_ms(samples, database, reducer, count):
    """The smallest duration bucket bound that holds 95% of the firings; None above the top finite bucket."""
    buckets = {}
    for labels, value in samples_of(samples, f'{DURATION}_bucket', database, reducer=reducer):
        bound = float(labels['le'])
        buckets[bound] = buckets.get(bound, 0.0) + value
    p95 = next((bound for bound in sorted(buckets) if buckets[bound] >= 0.95 * count), math.inf)
    return None if math.isinf(p95) else p95 * 1000


def window_costs(samples, database, seconds):
    """Summarises one window's metric delta for `database`. NOTES states what each value means."""
    reducers = {}
    for labels, value in samples_of(samples, f'{DURATION}_count', database):
        firings = int(value)
        if not firings:
            continue
        reducer = labels['reducer']
        duration_ms = total(samples, f'{DURATION}_sum', database, reducer=reducer) * 1000
        reducers[reducer] = {
            'firings': firings,
            'mean_ms': duration_ms / firings,
            'p95_bound_ms': p95_bound_ms(samples, database, reducer, firings),
            'cpu_ms_per_firing': total(samples, f'{CPU}_sum', database, reducer=reducer) * 1000 / firings,
            'busy_ms_per_second': duration_ms / seconds,
        }
    reducers = dict(sorted(reducers.items(), key=lambda item: -item[1]['busy_ms_per_second']))
    writes = {}
    for name, field in WRITES.items():
        for labels, value in samples_of(samples, name, database):
            if value:
                table = writes.setdefault(labels['table_name'].removeprefix('volatile_'), {})
                counts = table.setdefault(labels['reducer_or_query'], dict.fromkeys(WRITES.values(), 0))
                counts[field] += int(value)
    tables = {}
    for table, by_reducer in writes.items():
        entry = {'rows': 0, 'index_entries': 0, 'by_reducer': {}}
        for reducer, counts in sorted(by_reducer.items()):
            rows = counts['inserted'] + counts['deleted']
            index_entries = counts['index_inserted'] + counts['index_deleted']
            entry['rows'] += rows
            entry['index_entries'] += index_entries
            fired = reducers.get(reducer, {}).get('firings', 0)
            entry['by_reducer'][reducer] = dict(counts, rows=rows, index_entries=index_entries, firings=fired,
                rows_per_firing=rows / fired if fired else None,
                index_entries_per_firing=index_entries / fired if fired else None)
        entry['rows_per_second'] = entry['rows'] / seconds
        entry['index_entries_per_second'] = entry['index_entries'] / seconds
        tables[table] = entry
    tables = dict(sorted(tables.items(), key=lambda item: -item[1]['rows']))
    per_second = {field: total(samples, name, database) / seconds for name, field in DATABASE_COUNTERS.items()}
    return {'seconds': seconds, 'reducers': reducers, 'tables': tables, 'per_second': per_second}


def reads(phases):
    """{what: reads} of one creature round, and what one move adds to the creature rounds beside it."""
    def firings(window, reducer):
        count = window['reducers'].get(reducer, {}).get('firings', 0)
        if not count:
            raise ValueError(f'{reducer} did not run')
        return count

    found = {}
    for field in ('index_seeks', 'rows_scanned'):
        def read(window):
            return window['per_second'][field] * window['seconds']

        a_round = statistics.median(read(window) / firings(window, 'tick_creatures') for window in phases['idle']['windows'])
        found[f'{field} per creature round'] = a_round
        found[f'{field} per move'] = statistics.median(
            (read(window) - a_round * firings(window, 'tick_creatures')) / firings(window, 'native_world_motion')
            for window in phases['motion']['windows'])
    return found


def over_limit(found, limits):
    """The reads above their limit. A limit without a count, or a count without a limit, is a mistake."""
    if found.keys() != limits.keys():
        raise ValueError(f'read limits name {sorted(limits)}, and the run counts {sorted(found)}')
    return [name for name, count in found.items() if count > limits[name]]


LOOKUP_METRICS = ('lookups', 'empty or repeated', 'rows')
GROUP_CASES = [('party-2 debug_kill_creature', 'party-5 debug_kill_creature'),
               ('raid-5 gw_group_loot_method', 'raid-40 gw_group_loot_method')]


def lookup_failures(found, baseline):
    if baseline.keys() != found.keys():
        raise ValueError(f'lookup cases differ: {sorted(baseline.keys() ^ found.keys())}')
    for run in (baseline, found):
        for name, tables in run.items():
            if not tables or any(len(values) != len(LOOKUP_METRICS) for values in tables.values()):
                raise ValueError(f'{name} needs {LOOKUP_METRICS} for each table')
    failures = []
    cases = [(name, None) for name in found] + [(large, small) for small, large in GROUP_CASES if large in found]
    for name, small in cases:
        for index, metric in enumerate(LOOKUP_METRICS):
            def counts(run):
                tables = Counter({t: v[index] for t, v in run[name].items()})
                if small:
                    tables.subtract({t: v[index] for t, v in run[small].items()})
                return tables

            old, new = counts(baseline), counts(found)
            limit = old.total() + abs(old.total()) // 50
            if new.total() > limit:
                table = (new - old).most_common(1)[0][0]
                label = f'{name} growth from {small.split()[0]}' if small else name
                failures.append(f'{label} {metric} {old.total()} -> {new.total()} (limit {limit}), '
                                f'{table} {old[table]} -> {new[table]}')
    return failures


def check_lookups(args):
    with tempfile.TemporaryDirectory() as root:
        directory = Path(root)
        (directory / 'clock').write_text('1700000000000000')
        with patch.dict(os.environ, LYRACORE_READ_BENCH=root), Host(args.host, args.module, seeded=True) as host:
            if 'READS claim_operator ' not in host.log_text():
                raise SystemExit('Build the benchmark Host with bench/reads.patch as in docs/testing.md.')
            try:
                found = lookup_cases(host, directory)
            finally:
                for client in host.clients:
                    client.close()
    for name, tables in found.items():
        print(name, dict(zip(LOOKUP_METRICS, map(sum, zip(*tables.values())), strict=True)))
    limits = json.loads(READ_LIMITS.read_text())
    if args.update_lookups:
        crowd = json.dumps(limits['crowd'], indent=2).replace('\n', '\n  ')
        cases = []
        for name, tables in found.items():
            entries = [f'"{table}":{json.dumps(values, separators=(",", ":"))}' for table, values in sorted(tables.items())]
            lines = [', '.join(entries[i:i+10]) for i in range(0, len(entries), 10)]
            cases.append(f'    "{name}": {{\n      ' + ',\n      '.join(lines) + '\n    }')
        READ_LIMITS.write_text('{\n  "crowd": ' + crowd + ',\n  "operations": {\n' + ',\n'.join(cases) + '\n  }\n}\n')
    elif failures := lookup_failures(found, limits['operations']):
        raise SystemExit('\n'.join(failures + ['For an intended increase, rerun with --update-lookups and review read-limits.json.']))


def missing_metrics(samples):
    names = {name for name, _ in samples}
    return [name for name in ADR_METRICS if name not in names and f'{name}_count' not in names]


def activity_rate(name, window):
    """Inserts per second of the phase's ACTIVITY table by its reducer, or None for an idle phase."""
    if name not in ACTIVITY:
        return None
    table, reducer = ACTIVITY[name]
    written = window['tables'].get(table, {}).get('by_reducer', {}).get(reducer, {})
    return written.get('inserted', 0) / window['seconds']


def stopped_early(rates):
    """Whether an activity fell to below half of its median rate in some window."""
    return any(rate < statistics.median(rates) / 2 or not rate for rate in rates)


def largest(phase, key, field, count):
    """The `count` names with the largest summed `field` over the phase's windows."""
    sums = {}
    for window in phase['windows']:
        for name, entry in window[key].items():
            sums[name] = sums.get(name, 0) + entry[field]
    return sorted(sums, key=lambda name: -sums[name])[:count]


def ranked(phase):
    """The reducers and tables a phase's summary shows: the tracked reducers, the five largest by busy
    time, and the three tables with the most rows."""
    busiest = largest(phase, 'reducers', 'busy_ms_per_second', 5)
    return [*TRACKED_REDUCERS, *(name for name in busiest if name not in TRACKED_REDUCERS)], largest(phase, 'tables', 'rows', 3)


def window_rows(window, reducers, tables):
    """(label, value) rows of one window for the given reducers and tables, for printing and comparing."""
    rows = []
    for reducer in reducers:
        cost = window['reducers'].get(reducer, {})
        rows += [(f'{reducer} busy ms/s', cost.get('busy_ms_per_second', 0.0)),
                 (f'{reducer} firings/s', cost.get('firings', 0) / window['seconds']),
                 (f'{reducer} mean ms', cost.get('mean_ms')),
                 (f'{reducer} p95 bucket ms', cost.get('p95_bound_ms')),
                 (f'{reducer} cpu ms/firing', cost.get('cpu_ms_per_firing'))]
    for table in tables:
        entry = window['tables'].get(table, {'rows_per_second': 0.0, 'index_entries_per_second': 0.0, 'by_reducer': {}})
        rows += [(f'{table} rows/s', entry['rows_per_second']),
                 (f'{table} index entries/s', entry['index_entries_per_second'])]
        for reducer in TRACKED_REDUCERS:
            written = entry['by_reducer'].get(reducer)
            if written and written['firings']:
                rows += [(f'{table} rows/firing of {reducer}', written['rows_per_firing']),
                         (f'{table} index entries/firing of {reducer}', written['index_entries_per_firing'])]
    rows += [(f'{name}/s', value) for name, value in window['per_second'].items()]
    rows += [('commit log bytes/s', window['commit_log_bytes_per_second']),
             ('Host CPU cores', window['host_cpu_cores']),
             ('driver CPU cores', window['driver_cpu_cores'])]
    return rows


def spread(phase, reducers, tables):
    """{label: (median, min, max)} over the phase's windows; a label missing from a window is skipped there."""
    values = {}
    for window in phase['windows']:
        for label, value in window_rows(window, reducers, tables):
            values.setdefault(label, [])
            if value is not None:
                values[label].append(value)
    return {label: (statistics.median(found), min(found), max(found)) if found else (None, None, None)
            for label, found in values.items()}


def number(value):
    if value is None:
        return '-'
    return f'{value:,.0f}' if abs(value) >= 100 else f'{value:.3f}'


def cell(values):
    middle, low, high = values
    if middle is None:
        return '-'
    return number(middle) if low == high else f'{number(middle)} ({number(low)}–{number(high)})'


def change(label, first, second):
    """The change of the medians. A p95 bucket bound gets none, and a change inside the combined spread
    of both results is marked as noise."""
    (a, low_a, high_a), (b, low_b, high_b) = first, second
    if 'p95 bucket' in label or not a or b is None:
        return '-'
    noise = ' (noise)' if max(low_a, low_b) <= min(high_a, high_b) else ''
    return f'{(b - a) / a * 100:+.1f}%{noise}'


def comparison(first, second):
    """A Markdown table of each phase's summary rows in both results: median (min–max) and the change."""
    lines = []
    for key in ('cpu_model', 'parameters'):
        if first.get(key) != second.get(key):
            lines.append(f'Warning: the results differ in {key}; ADR 0012 compares runs from one machine with one set of parameters.')
    lines += ['| Phase | Measure | A | B | Change |', '| --- | --- | ---: | ---: | ---: |']
    for name in PHASES:
        if name not in first['phases'] or name not in second['phases']:
            continue
        a_phase, b_phase = first['phases'][name], second['phases'][name]
        (a_reducers, a_tables), (b_reducers, b_tables) = ranked(a_phase), ranked(b_phase)
        reducers = [*a_reducers, *(reducer for reducer in b_reducers if reducer not in a_reducers)]
        tables = [*a_tables, *(table for table in b_tables if table not in a_tables)]
        a, b = spread(a_phase, reducers, tables), spread(b_phase, reducers, tables)
        for label in [*a, *(label for label in b if label not in a)]:
            a.setdefault(label, (None, None, None))
            b.setdefault(label, (None, None, None))
            lines.append(f'| {name} | {label} | {cell(a[label])} | {cell(b[label])} | {change(label, a[label], b[label])} |')
    return '\n'.join(lines)


def summary(result):
    lines = ['| Phase | Measure | Median (min–max) |', '| --- | --- | ---: |']
    for name, phase in result['phases'].items():
        rows = spread(phase, *ranked(phase))
        lines += [f'| {name} | {label} | {cell(values)} |' for label, values in rows.items()]
    return '\n'.join(lines)


def commit_log_bytes(data):
    return sum(path.stat().st_size for path in data.glob('replicas/*/clog/*') if path.is_file())


class Layout:
    """Where each Character and creature stands. Group g centres at (x0 + g * spacing, y0). Each
    Character faces +y, and its paired creature stands 1.5 yd in front of it facing back."""

    def __init__(self, args, x0=3000.0, y0=3000.0):
        self.characters, self.creatures = [], []
        per_group = args.characters // args.groups
        for index in range(args.characters):
            group, slot = divmod(index, per_group)
            centre = x0 + group * args.group_spacing
            self.characters.append((centre + (slot - per_group / 2) * 4, y0, 0.0, FACING_CREATURE))
        for index in range(args.pairs):
            x, y, z, _ = self.characters[index]
            self.creatures.append(((x, y + 1.5, z, 3 * math.pi / 2), False))
        creatures_per_group = args.creatures // args.groups
        wanderers = args.creatures // 2
        golden = math.pi * (3 - math.sqrt(5))
        for index in range(args.creatures - args.pairs):
            group = index % args.groups
            ring = index // args.groups
            radius = 10 + (args.radius - 10) * math.sqrt((ring + 0.5) / creatures_per_group)
            angle = ring * golden
            centre = x0 + group * args.group_spacing
            place = (centre + radius * math.cos(angle), y0 + radius * math.sin(angle), 0.0, angle)
            self.creatures.append((place, index < wanderers))


def host_metadata(host, binary):
    git = lambda *command: subprocess.run(['git', *command], cwd=ROOT, capture_output=True, text=True).stdout.strip()
    cpu = next((line.split(':', 1)[1].strip() for line in Path('/proc/cpuinfo').read_text().splitlines()
                if line.startswith('model name')), platform.processor())
    return {
        'date': datetime.now(timezone.utc).isoformat(timespec='seconds'),
        'tool_commit': git('rev-parse', 'HEAD'),
        'host_binary_sha256': hashlib.sha256(Path(binary).read_bytes()).hexdigest(),
        'module_sha256': hashlib.sha256(host.module.read_bytes()).hexdigest(),
        'cpu_model': cpu,
        'cpu_threads': os.cpu_count(),
        'python': platform.python_version(),
    }


def create_template(host, outfit=False):
    """The benchmark creature template; outfitted, a level 60 that hits as hard as a level 60 does."""
    fields = creature_fields(host)
    host.sql(f'INSERT INTO game_faction_template (id,faction,faction_group,friend_group,enemy_group,enemy_0,enemy_1,enemy_2,enemy_3,'
             f'friend_0,friend_1,friend_2,friend_3) VALUES ({NEUTRAL_FACTION_TEMPLATE},0,0,0,0,0,0,0,0,0,0,0,0)')
    fields.update(health=HEALTH, max_level_health=HEALTH, max_level=fields['level'], faction_template=NEUTRAL_FACTION_TEMPLATE)
    if outfit:
        fields.update(level=OUTFIT_LEVEL, max_level=OUTFIT_LEVEL, damage_min=OUTFIT_CREATURE_DAMAGE[0],
                      damage_max=OUTFIT_CREATURE_DAMAGE[1])
    before = {row[0] for row in host.rows('SELECT entry FROM game_creature_template')}
    host.call('operator_apply_creature_edits', [[{'createCreature': {'fields': fields}}]])
    (entry,) = {row[0] for row in host.rows('SELECT entry FROM game_creature_template')} - before
    return entry


# Aura kinds and parameters from lyracore_shared::spell::taxonomy, as (kind, eff_p0, amount).
A_MOD_STAT, A_MOD_RESISTANCE, A_MOD_COMBAT, A_MOD_DAMAGE_TAKEN = 0xA0, 0xA1, 0xA3, 0xA6
A_MOD_STAT_PCT, A_SPELLMOD_PCT, A_MOD_DETECT_RANGE, A_MOD_HEALING, A_INERT = 0xAA, 0xAD, 0xB2, 0xB8, 0xB9
A_MOD_HEALTH_REGEN, A_MOD_SCHOOL_CRIT, A_MOD_DAMAGE_DONE_PCT = 0xC2, 0xD2, 0xD3
STAT_STR, STAT_AGI, STAT_STA, STAT_ALL = 0, 1, 2, 0xFF
COMBAT_ATTACK_POWER, COMBAT_CRIT, COMBAT_HIT, COMBAT_ATTACK_POWER_PCT = 0, 1, 2, 14
PHYSICAL, FIRE = 0x01, 0x04
# A level 60 warrior's buffs: 12 that the melee folds read and 8 that they scan past.
OUTFIT_CHARACTER_AURAS = (
    (A_MOD_STAT, STAT_STR, 20), (A_MOD_STAT, STAT_AGI, 20), (A_MOD_STAT, STAT_STA, 20),
    (A_MOD_STAT_PCT, STAT_ALL, 10), (A_MOD_COMBAT, COMBAT_ATTACK_POWER, 185),
    (A_MOD_COMBAT, COMBAT_CRIT, 3), (A_MOD_COMBAT, COMBAT_HIT, 2),
    (A_MOD_COMBAT, COMBAT_ATTACK_POWER_PCT, 10), (A_MOD_DAMAGE_DONE_PCT, PHYSICAL, 5),
    (A_MOD_RESISTANCE, PHYSICAL, 300), (A_MOD_RESISTANCE, FIRE, 60), (A_MOD_SCHOOL_CRIT, PHYSICAL, 1),
    (A_INERT, 0, 0), (A_INERT, 0, 0), (A_INERT, 0, 0), (A_INERT, 0, 0),
    (A_MOD_HEALING, 0x7f, 30), (A_MOD_HEALTH_REGEN, 0, 10), (A_MOD_DETECT_RANGE, 0, 5), (A_SPELLMOD_PCT, 0, 10),
)
# What a warrior leaves on its target: Sunder Armor, Demoralizing Shout, a weapon-damage-taken debuff
# and two debuffs the folds scan past.
OUTFIT_CREATURE_AURAS = (
    (A_MOD_RESISTANCE, PHYSICAL, -450), (A_MOD_COMBAT, COMBAT_ATTACK_POWER, -140),
    (A_MOD_DAMAGE_TAKEN, PHYSICAL, 5), (A_INERT, 0, 0), (A_INERT, 0, 0),
)
# With --raid, inert Auras fill every buff slot of a Character and every debuff slot of its creature.
RAID_CHARACTER_AURAS = OUTFIT_CHARACTER_AURAS + ((A_INERT, 0, 0),) * (32 - len(OUTFIT_CHARACTER_AURAS))
RAID_CREATURE_AURAS = OUTFIT_CREATURE_AURAS + ((A_INERT, 0, 0),) * (16 - len(OUTFIT_CREATURE_AURAS))
OUTFIT_LEVEL = 60
OUTFIT_SKILL = 5 * OUTFIT_LEVEL
# A level 60 normal creature's melee damage range.
OUTFIT_CREATURE_DAMAGE = (130, 180)
BUFF_SLOTS = 32
ARMOR, WEAPON, MAIL, CLOTH, MISC, SHIELD, ONE_HANDED_SWORD, BOW = 4, 2, 3, 1, 0, 6, 7, 2
# Every equipment slot but shirt and tabard: (slot, inventory type, class, subclass, item fields).
OUTFIT_ITEMS = (
    (0, 1, ARMOR, MAIL, dict(stat_strength=20, stat_stamina=20, stat_armor=500, stat_crit=1)),
    (1, 2, ARMOR, MISC, dict(stat_strength=10, stat_agility=8, stat_hit=1)),
    (2, 3, ARMOR, MAIL, dict(stat_strength=15, stat_stamina=15, stat_armor=450, fire_res=10)),
    (4, 5, ARMOR, MAIL, dict(stat_strength=25, stat_stamina=25, stat_armor=700)),
    (5, 6, ARMOR, MAIL, dict(stat_strength=15, stat_agility=10, stat_armor=380)),
    (6, 7, ARMOR, MAIL, dict(stat_strength=25, stat_stamina=20, stat_armor=600)),
    (7, 8, ARMOR, MAIL, dict(stat_agility=15, stat_stamina=15, stat_armor=420)),
    (8, 9, ARMOR, MAIL, dict(stat_strength=12, stat_stamina=10, stat_armor=270)),
    (9, 10, ARMOR, MAIL, dict(stat_strength=15, stat_agility=10, stat_armor=380, stat_crit=1)),
    (10, 11, ARMOR, MISC, dict(stat_strength=8, stat_stamina=10, stat_hit=1)),
    (11, 11, ARMOR, MISC, dict(stat_agility=10, stat_stamina=8)),
    (12, 12, ARMOR, MISC, dict(stat_strength=10, nature_res=10)),
    (13, 12, ARMOR, MISC, dict(stat_agility=10, shadow_res=10)),
    (14, 16, ARMOR, CLOTH, dict(stat_agility=12, stat_stamina=10, stat_armor=60)),
    (15, 21, WEAPON, ONE_HANDED_SWORD, dict(stat_strength=10, stat_crit=1, damage_min=95, damage_max=177, delay_ms=2600)),
    (16, 14, ARMOR, SHIELD, dict(stat_stamina=15, stat_armor=2500, block_value=40)),
    (17, 15, WEAPON, BOW, dict(stat_agility=5, damage_min=60, damage_max=112, delay_ms=3000)),
)
# ItemTemplate columns that `operator_apply_item_edits` keeps out of an edit.
ITEM_KEPT_COLUMNS = (
    'entry', 'damage_school', 'lock_id', 'money_min', 'money_max', 'required_spell', 'required_honor_rank', 'duration_secs',
    'extra_flags', 'wrapped_gift',
    *(f'spellppmrate_{n}' for n in range(1, 6)), *(f'spellcategory_{n}' for n in range(1, 6)),
    *(f'spellcharges_{n}' for n in range(1, 6)),
)


def create_outfit_items(host):
    """Creates one Item template per entry of OUTFIT_ITEMS and returns their entries in that order."""
    result = host.sql('SELECT * FROM game_item_template WHERE class = 4')[0]
    columns = [column['name']['some'] for column in result['schema']['elements']]
    base = {name: value for name, value in zip(columns, result['rows'][0]) if name not in ITEM_KEPT_COLUMNS}
    stats = ('stat_strength', 'stat_agility', 'stat_stamina', 'stat_intellect', 'stat_spirit', 'stat_crit',
             'stat_hit', 'stat_armor', 'block_value', 'holy_res', 'fire_res', 'nature_res', 'frost_res',
             'shadow_res', 'arcane_res')
    base.update({stat: 0 for stat in stats}, damage_min=0.0, damage_max=0.0, delay_ms=0, required_level=0,
                required_skill=0, required_skill_rank=0, required_reputation_faction=0,
                required_reputation_rank=0, allowed_class=0xFFFFFFFF, allowed_race=0xFFFFFFFF,
                max_durability=100, quality=4, item_level=70, bonding=0, random_property=0,
                **{f'spellid_{n}': 0 for n in range(1, 6)})
    edits = [{'createItem': {'fields': {**base, 'name': f'Benchmark piece {slot}', 'inventory_type': inventory_type,
                                        'class': item_class, 'subclass': subclass, **fields}}}
             for slot, inventory_type, item_class, subclass, fields in OUTFIT_ITEMS]
    before = {row[0] for row in host.rows('SELECT entry FROM game_item_template')}
    host.call('operator_apply_item_edits', [edits])
    return sorted({row[0] for row in host.rows('SELECT entry FROM game_item_template')} - before)


def put_under_auras(host, unit, caster, debuff, auras):
    """Fills the unit's first buff or debuff slots with inert Auras, then gives each its kind,
    parameter and amount, which is all the folds read of an Aura."""
    host.call('debug_fill_aura_slots', [unit, caster, debuff, len(auras)])
    first = BUFF_SLOTS if debuff else 0
    for offset, (kind, parameter, amount) in enumerate(auras):
        host.sql(f'UPDATE game_aura SET eff_kind = {kind}, eff_p0 = {parameter}, amount = {amount} '
                 f'WHERE target_guid = {unit} AND slot = {first + offset}')


def outfit(host, characters, creatures, item_entries, raid=False):
    """Makes each Character a level 60 in OUTFIT_ITEMS under OUTFIT_CHARACTER_AURAS, with every skill it
    has at its level 60 cap, and puts each engaged creature under OUTFIT_CREATURE_AURAS cast by its
    Character. Items move into their slots by SQL, so no equip check needs the Character to know a
    weapon or armor skill."""
    for guid in characters:
        host.call('debug_set_level', [guid, OUTFIT_LEVEL])
        host.sql(f'UPDATE game_player_skill SET current = {OUTFIT_SKILL}, max_rank = {OUTFIT_SKILL} '
                 f'WHERE character_guid = {guid}')
        host.sql(f'DELETE FROM game_item_instance WHERE owner_guid = {guid}')
        for (slot, *_), entry in zip(OUTFIT_ITEMS, item_entries):
            host.call('debug_grant_item', [guid, entry, 1])
            [(item,)] = host.rows(f'SELECT guid FROM game_item_instance WHERE owner_guid = {guid} AND entry = {entry}')
            host.sql(f'UPDATE game_item_instance SET slot = {slot} WHERE guid = {item}')
        put_under_auras(host, guid, guid, False, RAID_CHARACTER_AURAS if raid else OUTFIT_CHARACTER_AURAS)
        host.sql(f'UPDATE game_world_entity SET health = {HEALTH}, max_health = {HEALTH} WHERE guid = {guid}')
    for creature, character in zip(creatures, characters):
        put_under_auras(host, creature, character, True, RAID_CREATURE_AURAS if raid else OUTFIT_CREATURE_AURAS)


def spawn_creatures(host, entry, layout):
    edits = [{'createCreature': {'entry': entry, 'placement': dict(map_id=0, x=x, y=y, z=z, orientation=o,
              movement_type=MOVEMENT_IDLE, rest=None, respawn_secs=WANDERING_RESPAWN_SECS if wanders else STANDING_RESPAWN_SECS)}}
             for (x, y, z, o), wanders in layout.creatures]
    for start in range(0, len(edits), SPAWN_BATCH):
        host.call('operator_apply_spawn_edits', [edits[start:start + SPAWN_BATCH]])
    host.wait_until(lambda: len(host.rows(f'SELECT guid FROM game_world_entity WHERE entry = {entry}')) == len(edits),
                    f'{len(edits)} benchmark creatures did not spawn', timeout=60)
    return sorted(row[0] for row in host.rows(f'SELECT guid FROM game_creature_spawn WHERE entry = {entry}'))


def lookup_cases(host, directory):
    from check import spawn
    from headless import cast, creates

    found = {}

    def measure(name, reducer, action=None):
        start = host.log_path.stat().st_size
        if action:
            action()
        else:
            (directory / f'fire-{reducer}').touch()

        def result():
            with host.log_path.open('rb') as log:
                log.seek(start)
                for line in log:
                    if line.startswith(f'READS {reducer} '.encode()) and line.endswith(b'\n'):
                        tables = json.loads(line.split(b' ', 2)[2])
                        return {t.removeprefix('volatile_'): counts for t, counts in tables.items()}

        found[f'{name} {reducer}'] = host.wait_until(result, f'no reads for {name} {reducer}', timeout=5)

    def packet(opcode, body):
        client.send(opcode, body)
        return client.collect()

    def health(guid):
        return host.rows(f'SELECT health FROM game_world_entity WHERE guid = {guid}')[0][0]

    observer = host.enter_world('Observer', at=(0, 3000, 3000, 0))
    entry = create_template(host)
    for distance in (10, 1000):
        for offset in range(32):
            host.call('debug_spawn_at_feet', [observer.guid, entry, distance + offset])
    host.sql(f'UPDATE game_creature_spawn SET movement_type = {MOVEMENT_RANDOM} WHERE entry = {entry}')
    observer.collect()
    measure('creatures', 'tick_creatures')
    moving = host.rows('SELECT sx, sy FROM game_creature_spline')
    assert moving and all(math.dist(p, (3000, 3000)) < 60 for p in moving), moving

    guid = host.character('Caster', cls=8, at=(0, 3000, 3000, 0))
    client = host.connect('CASTER')
    assert client.read()[0] == 0x1ee
    measure('entry', 'native_world_receive', lambda: client.send(0x3d, struct.pack('<Q', guid)))
    assert guid in creates(client.collect())
    packet(0x26a, struct.pack('<Q', guid))
    measure('move', 'native_world_motion', lambda: packet(HEARTBEAT, struct.pack('<IIffffI', 0, 1000, 3002, 3000, 0, 0, 0)))
    assert host.rows(f'SELECT x FROM game_world_entity WHERE guid = {guid}') == [[3002]]

    target = spawn(host, guid, 51000, 2)
    host.call('debug_engage', [guid, target])
    before = health(target)
    measure('melee', 'tick_melee')
    assert health(target) < before
    target = spawn(host, guid, 51000, 15)
    host.call('debug_learn_spell', [guid, 133])
    host.sql('UPDATE game_spell SET cast_time_ms = 0, gcd_ms = 0, cost = 0 WHERE spell_id = 133')
    before = health(target)
    measure('cast', 'native_world_receive', lambda: packet(0x12e, cast(133, target)))
    assert host.rows(f'SELECT spell_id FROM game_pending_spell_impact WHERE target_guid = {target}') == [[133]]
    (directory / 'next').write_text('1700000001000000')
    (directory / 'next').replace(directory / 'clock')
    measure('hit', 'fire_spell_impact')
    assert health(target) < before

    host.sql('DELETE FROM game_creature_loot WHERE creature_entry = 51000')
    host.sql('INSERT INTO game_creature_loot (id,creature_entry,item_entry,chance_bp,count,group_id,quest_only) '
             'VALUES (5090901,51000,5090050,10000,1,0,false)')
    for i, (kind, size) in enumerate((('party', 2), ('party', 5), ('raid', 5), ('raid', 40))):
        members = [host.enter_world(character_name('Bench', i * 40 + j), at=(0, 4000 + i * 500, 3000, 0)).guid for j in range(size)]
        leader = members[0]
        host.call('debug_stage_meeting_stone_group', [leader, members[1:], kind == 'raid'])
        if kind == 'party':
            giver = spawn(host, leader, 51003, 2)
            for member in members:
                host.call('gw_accept_quest', [{'guid': member, 'ownership': None}, giver, 50900])
            target = spawn(host, leader, 51000, 2)
            host.call('debug_apply_damage', [target, 1, leader])
            measure(f'party-{size}', 'debug_kill_creature', lambda: host.call('debug_kill_creature', [leader, target]))
            assert host.rows(f'SELECT withheld FROM game_corpse_loot WHERE corpse_guid = {target}') == [[True]]
            for member in members:
                assert host.rows(f'SELECT counts FROM game_character_quest WHERE character_guid = {member}') == [[[1]]]
        else:
            actor = {'guid': leader, 'ownership': None}
            measure(f'raid-{size}', 'gw_group_loot_method', lambda: host.call('gw_group_loot_method', [actor, 1, 0, 2]))
            assert host.rows(f'SELECT loot_method FROM game_group WHERE leader_guid = {leader}') == [[1]]

    # The Module holds what earlier calls read, and stores a step only when it is longer than 4 yd.
    client = host.enter_world('Walker', at=(0, 7999, 3000, 0))
    client.send(0xfc)

    def move(opcode, x, orientation, seconds):
        (directory / 'next').write_text(f'170000000{seconds}000000')
        (directory / 'next').replace(directory / 'clock')
        packet(opcode, struct.pack('<IIffffI', 0, seconds * 1000, x, 3000, 0, orientation, 0))
        assert host.rows(f'SELECT x, orientation FROM game_world_entity WHERE guid = {client.guid}') == [[x, orientation]]

    # Four yards past the edge of its cell, which the viewer row still names.
    move(HEARTBEAT, 8004, 0, 2)
    measure('turn', 'native_world_motion', lambda: move(SET_FACING, 8004, 1, 3))

    [worn, *_] = host.rows(f'SELECT entry FROM game_item_instance WHERE owner_guid = {client.guid} AND slot < 19')
    host.sql(f'INSERT INTO game_item_set_item (entry,set_id) VALUES ({worn[0]},5090901)')
    move(HEARTBEAT, 7999, 1, 4)
    measure('step in a set', 'native_world_motion', lambda: move(HEARTBEAT, 7994, 1, 5))
    return found


def creatures_away_from_spawn(host, entry):
    spawns = {guid: (x, y) for guid, x, y in host.rows(f'SELECT guid, x, y FROM game_creature_spawn WHERE entry = {entry}')}
    return sum(math.dist(spawns[guid], (x, y)) > 0.5
               for guid, x, y in host.rows(f'SELECT guid, x, y FROM game_world_entity WHERE entry = {entry}'))


def set_wandering(host, entry, wanders):
    movement = MOVEMENT_RANDOM if wanders else MOVEMENT_IDLE
    host.sql(f'UPDATE game_creature_spawn SET movement_type = {movement} '
             f'WHERE entry = {entry} AND respawn_secs = {WANDERING_RESPAWN_SECS}')


def wounds(host, guids):
    """How many of the units lost health, and how many died or lost their benchmark maximum health."""
    wounded = failed = 0
    for guid in guids:
        [(health, max_health, dead)] = host.rows(f'SELECT health, max_health, dead FROM game_world_entity WHERE guid = {guid}')
        wounded += health < HEALTH
        failed += dead or max_health != HEALTH
    return wounded, failed


async def log_in(host, index, place):
    name = character_name('Bench', index)
    x, y, z, orientation = place
    guid = host.character(name, at=(0, x, y, z))
    host.sql(f'UPDATE game_character SET orientation = {orientation} WHERE guid = {guid}')
    reader, writer = await asyncio.open_connection('127.0.0.1', host.world_port)
    client = Client(reader, writer, guid, x, {'started': None, 'received_movements': 0, 'motion_ms': []})
    client.place = place
    challenge = await asyncio.wait_for(reader.readexactly(8), timeout=10)
    assert challenge[:4] == AUTH_CHALLENGE
    writer.write(auth_session(name.upper(), KEY, challenge[4:]))
    await writer.drain()
    opcode, body = await asyncio.wait_for(client.read(), timeout=10)
    assert opcode == 0x1ee and body[0] == 12, (opcode, body.hex())
    client.task = asyncio.create_task(client.drain())
    client.send(0x3d, struct.pack('<Q', guid))
    await client.fence()
    assert host.rows(f'SELECT guid FROM game_world_entity WHERE guid = {guid}'), f'{name} did not enter the world'
    client.send(0x26a, struct.pack('<Q', guid))
    host.sql(f'UPDATE game_world_entity SET health = {HEALTH}, max_health = {HEALTH} WHERE guid = {guid}')
    return client


class Runs:
    """Moves every Character as a client does: run along +x from its place to `length` yd away and
    back at `speed` yd/s, a start and a stop at each turn, and heartbeats at `hz` between them.
    `stop()` brings each Character back to its place, facing its creature."""

    def __init__(self, clients, speed, length, hz):
        self.clients, self.speed, self.length, self.hz = clients, speed, length, hz
        self.stopping = asyncio.Event()
        self.task = asyncio.create_task(self.run())

    async def send(self, opcode, flags, offset, orientation):
        timestamp = int((time.monotonic() - CLIENT_CLOCK) * 1000) + 1
        for client in self.clients:
            x, y, z, _ = client.place
            client.send(opcode, struct.pack('<IIffffI', flags, timestamp, x + offset, y, z, orientation, 0))
        await asyncio.gather(*(client.writer.drain() for client in self.clients))

    async def leg(self, start, end):
        direction = 1 if end > start else -1
        orientation = 0.0 if direction > 0 else math.pi
        await self.send(START_FORWARD, MOVEFLAG_FORWARD, start, orientation)
        began = time.monotonic()
        arrives = began + abs(end - start) / self.speed
        while (now := time.monotonic()) < arrives:
            if self.stopping.is_set() and direction > 0:
                end = start + direction * self.speed * (now - began)
                break
            await asyncio.sleep(min(1 / self.hz, arrives - now))
            if time.monotonic() < arrives:
                await self.send(HEARTBEAT, MOVEFLAG_FORWARD, start + direction * self.speed * (time.monotonic() - began), orientation)
        await self.send(STOP, 0, end, orientation)
        return end

    async def run(self):
        offset = 0.0
        while True:
            offset = await self.leg(offset, self.length if offset == 0.0 else 0.0)
            if self.stopping.is_set() and offset == 0.0:
                break
        await self.send(STOP, 0, 0.0, FACING_CREATURE)
        await asyncio.gather(*(client.fence() for client in self.clients))

    async def stop(self):
        self.stopping.set()
        await self.task


class Circles:
    """Moves every Character as a client does around a circle of `radius` yd that starts and ends at
    its place, at `speed` yd/s with heartbeats at `hz`, so its chasing creature re-plans within one
    cell. `stop()` finishes the lap and turns each Character back to face its creature."""

    def __init__(self, clients, speed, radius, hz):
        self.clients, self.speed, self.radius, self.hz = clients, speed, radius, hz
        self.stopping = asyncio.Event()
        self.task = asyncio.create_task(self.run())

    async def send(self, opcode, flags, angle, facing=None):
        timestamp = int((time.monotonic() - CLIENT_CLOCK) * 1000) + 1
        orientation = (angle + math.pi / 2) % (2 * math.pi) if facing is None else facing
        for client in self.clients:
            x, y, z, _ = client.place
            at_x = x - self.radius + self.radius * math.cos(angle)
            at_y = y + self.radius * math.sin(angle)
            client.send(opcode, struct.pack('<IIffffI', flags, timestamp, at_x, at_y, z, orientation, 0))
        await asyncio.gather(*(client.writer.drain() for client in self.clients))

    async def run(self):
        await self.send(START_FORWARD, MOVEFLAG_FORWARD, 0.0)
        self.began = time.monotonic()
        while True:
            await asyncio.sleep(1 / self.hz)
            angle = self.speed * (time.monotonic() - self.began) / self.radius
            if self.stopping.is_set() and angle >= self.end:
                break
            await self.send(HEARTBEAT, MOVEFLAG_FORWARD, angle)
        await self.send(STOP, 0, self.end)
        await self.send(STOP, 0, self.end, FACING_CREATURE)
        await asyncio.gather(*(client.fence() for client in self.clients))

    async def stop(self):
        lap = 2 * math.pi
        angle = self.speed * (time.monotonic() - self.began) / self.radius
        self.end = (math.floor(angle / lap) + 1) * lap
        self.stopping.set()
        await self.task


async def observe(host):
    samples = parse_metrics((await asyncio.to_thread(host.request, '/v1/metrics')).decode())
    return (samples, usage(host.pid)[0], resource.getrusage(resource.RUSAGE_SELF),
            commit_log_bytes(host.data), time.monotonic())


async def measure(host, database, clients, seconds, windows):
    """Measures `windows` consecutive windows of `seconds` each. Returns them and the last samples."""
    measured = []
    before, cpu, own, log_bytes, started = await observe(host)
    for _ in range(windows):
        await asyncio.sleep(seconds)
        after, cpu_end, own_end, log_bytes_end, ended = await observe(host)
        if any(client.closed for client in clients):
            raise ConnectionError('a Headless Client closed during the benchmark')
        elapsed = ended - started
        window = window_costs(delta(before, after), database, elapsed)
        window.update(commit_log_bytes_per_second=(log_bytes_end - log_bytes) / elapsed,
                      host_cpu_cores=(cpu_end - cpu) / elapsed,
                      driver_cpu_cores=(own_end.ru_utime + own_end.ru_stime - own.ru_utime - own.ru_stime) / elapsed)
        measured.append(window)
        before, cpu, own, log_bytes, started = after, cpu_end, own_end, log_bytes_end, ended
    return measured, after


async def end_combat(host, clients):
    """Each Character stops attacking; the Shard forgets the fight and every unit is healed, with no
    rage left. SQL skips the regeneration flag a unit write would clear, so it clears it too."""
    for client in clients:
        client.send(ATTACK_STOP)
    await asyncio.gather(*(client.fence() for client in clients))
    host.sql('DELETE FROM game_melee_attack')
    host.sql('DELETE FROM game_threat')
    host.sql(f'UPDATE game_world_entity SET health = {HEALTH}, power = 0, regeneration_pending = false WHERE max_health = {HEALTH}')


async def run(host, args):
    database = host.identity()['__identity__'].removeprefix('0x').lower()
    layout = Layout(args)
    args.outfit = args.outfit or args.raid
    entry = create_template(host, args.outfit)
    creatures = spawn_creatures(host, entry, layout)
    clients = []
    pings = asyncio.create_task(keep_alive(clients))
    try:
        for index, place in enumerate(layout.characters):
            clients.append(await log_in(host, index, place))
        if args.outfit:
            outfit(host, [client.guid for client in clients], creatures[:args.pairs], create_outfit_items(host),
                   args.raid)
        paired = [*creatures[:args.pairs], *(client.guid for client in clients[:args.pairs])]
        phases = {}
        for name in args.phases:
            runs = None
            if name == 'wander':
                set_wandering(host, entry, True)
            elif name == 'motion':
                runs = Runs(clients, args.speed, args.run_length, args.hz)
            elif name == 'combat':
                for client, creature in zip(clients[:args.pairs], creatures):
                    host.call('debug_engage', [client.guid, creature])
                    host.call('debug_engage', [creature, client.guid])
            elif name == 'chase':
                for client, creature in zip(clients[:args.pairs], creatures):
                    host.call('debug_engage', [creature, client.guid])
                runs = Circles(clients[:args.pairs], args.speed, args.circle_radius, args.hz)
            await asyncio.sleep(args.warmup)
            print(f'measuring {name} for {args.repeat} x {args.seconds / args.repeat:g} s', file=sys.stderr, flush=True)
            windows, samples = await measure(host, database, clients, args.seconds / args.repeat, args.repeat)
            phase = {'windows': windows}
            rates = [activity_rate(name, window) for window in windows]
            if name in ACTIVITY:
                phase['activity'] = {'table': ACTIVITY[name][0], 'reducer': ACTIVITY[name][1], 'inserts_per_second': rates}
                if stopped_early(rates):
                    raise AssertionError(f'the {name} activity stopped early: {rates} inserts/s')
            if name == 'wander':
                phase['creatures_away_from_spawn'] = creatures_away_from_spawn(host, entry)
                set_wandering(host, entry, False)
            elif name == 'motion':
                await runs.stop()
            elif name == 'chase':
                await runs.stop()
                await end_combat(host, clients)
            elif name == 'combat':
                phase['wounded'], failed = wounds(host, paired)
                if phase['wounded'] != len(paired) or failed:
                    raise AssertionError(f'of {len(paired)} paired units {phase["wounded"]} were wounded and '
                                         f'{failed} died or lost their maximum health')
                await end_combat(host, clients)
            elif name == 'idle_end':
                fights = host.rows('SELECT attacker_guid FROM game_melee_attack')
                if fights:
                    raise AssertionError(f'{len(fights)} units still fought after the combat phase')
            phases[name] = phase
        return phases, missing_metrics(samples)
    finally:
        pings.cancel()
        await asyncio.gather(*(client.close() for client in clients), return_exceptions=True)


def stop(exception):
    """A signal handler that disarms the alarm and further signals, so that the Host stop that follows
    is not interrupted, then raises `exception`."""
    def handler(signum, _frame):
        signal.alarm(0)
        for ignored in (signal.SIGTERM, signal.SIGHUP, signal.SIGALRM):
            signal.signal(ignored, signal.SIG_IGN)
        raise exception(f'stopped by signal {signal.Signals(signum).name}')
    return handler


def reaper(pid):
    """A process that kills `pid` once this driver has gone, even by SIGKILL."""
    script = 'while kill -0 "$1" 2>/dev/null; do sleep 1; done; kill -9 "$2" 2>/dev/null'
    return subprocess.Popen(['sh', '-c', script, 'unit-bench-reaper', str(os.getpid()), str(pid)], start_new_session=True)


def benchmark(args):
    signal.signal(signal.SIGTERM, stop(SystemExit))
    signal.signal(signal.SIGHUP, stop(SystemExit))
    signal.signal(signal.SIGALRM, stop(TimeoutError))
    signal.alarm(args.timeout)
    started = time.monotonic()
    guard = None
    try:
        with Host(args.host, args.module, seeded=True) as host:
            guard = reaper(host.pid)
            try:
                phases, missing = asyncio.run(run(host, args))
            except BaseException:
                print('\n'.join(host.log_text().splitlines()[-60:]), file=sys.stderr)
                raise
            metadata = host_metadata(host, args.host)
    finally:
        signal.alarm(0)
        if guard:
            guard.kill()
            guard.wait()
    parameters = {key: getattr(args, key) for key in ('characters', 'creatures', 'groups', 'group_spacing', 'radius',
                  'pairs', 'warmup', 'seconds', 'repeat', 'hz', 'speed', 'run_length', 'circle_radius')}
    if args.outfit:
        parameters['outfit'] = True
    if args.raid:
        parameters['raid'] = True
    return dict(metadata, label=args.label, parameters=parameters, wall_seconds=time.monotonic() - started,
                missing_metrics=missing, notes=NOTES, phases=phases)


def output_path(label):
    stem = f'{date.today().isoformat()}-{label}'
    path, number = RESULTS / f'{stem}.json', 2
    while path.exists():
        path, number = RESULTS / f'{stem}-{number}.json', number + 1
    return path


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument('--compare', nargs=2, type=Path, metavar=('A', 'B'), help='print two results side by side and exit')
    mode.add_argument('--check-lookups', action='store_true', help='check individual reducer reads on the benchmark Host')
    mode.add_argument('--update-lookups', action='store_true', help='record individual reducer reads as the new baseline')
    mode.add_argument('--check-reads', action='store_true',
                      help=f'run the idle and motion phases for one crowd and fail above a limit in {READ_LIMITS.name}')
    parser.add_argument('--host', type=Path, help='spacetimedb-standalone built by prepare-host.py')
    parser.add_argument('--module', type=Path, default=MODULE)
    parser.add_argument('--label', help='the commit the Module and Host were built from; names the result file')
    parser.add_argument('--output', type=Path, help=f'result file; default {RESULTS.relative_to(ROOT)}/<date>-<label>.json without --quick')
    parser.add_argument('--characters', type=int, default=40)
    parser.add_argument('--creatures', type=int, default=800)
    parser.add_argument('--groups', type=int, default=4)
    parser.add_argument('--group-spacing', type=float, default=200, help='yards between group centres')
    parser.add_argument('--radius', type=float, default=60, help='yards from a group centre to its farthest creature')
    parser.add_argument('--pairs', type=int, default=40, help='Characters that fight their own creature in the combat phase')
    parser.add_argument('--warmup', type=float, default=10)
    parser.add_argument('--seconds', type=float, default=60, help='measured seconds per phase')
    parser.add_argument('--repeat', type=int, default=3, help='windows the measured seconds of a phase split into')
    parser.add_argument('--hz', type=float, default=2, help='heartbeats per second of a running Character')
    parser.add_argument('--speed', type=float, default=7, help='yards per second of a running Character')
    parser.add_argument('--run-length', type=float, default=40, help='yards of each run before a Character turns')
    parser.add_argument('--outfit', action='store_true',
                        help='each Character a level 60 in 17 Items with stats under 20 Auras, each paired creature under 5')
    parser.add_argument('--raid', action='store_true',
                        help='--outfit with every Character under 32 Auras and each paired creature under 16')
    parser.add_argument('--circle-radius', type=float, default=8, help='yards of the circle a chased Character runs')
    parser.add_argument('--quick', action='store_true', help='5 s warm-up and 15 s phases; writes no result unless --output')
    parser.add_argument('--timeout', type=int, default=900, help='seconds before the run stops its Host and fails')
    args = parser.parse_args()
    args.phases = PHASES
    if args.compare:
        first, second = (json.loads(path.read_text()) for path in args.compare)
        print(comparison(first, second))
        return
    if not args.host:
        parser.error('--host is required unless --compare is given')
    if args.check_lookups or args.update_lookups:
        return check_lookups(args)
    if args.quick:
        args.warmup, args.seconds = 5, 15
    if args.check_reads:
        args.phases = ('idle', 'motion')
        vars(args).update(READ_CHECK)
    if (args.groups < 1 or args.characters < args.groups or args.characters % args.groups
            or not 0 < args.pairs <= args.characters or args.creatures < args.pairs + args.groups
            or args.radius <= 10 or args.timeout < 1 or args.repeat < 1
            or any(not math.isfinite(value) or value <= 0
                   for value in (args.group_spacing, args.warmup, args.seconds, args.hz, args.speed, args.run_length))):
        parser.error('needs characters a multiple of groups, 1 to characters pairs, pairs + groups <= creatures, '
                     'a radius over 10 yd, at least one window and positive times, speed and run length')
    if not args.quick and not args.check_reads and not args.output and not args.label:
        parser.error('a result file needs --label or --output')
    result = benchmark(args)
    output = args.output or (None if args.quick or args.check_reads else output_path(args.label))
    if output:
        output.parent.mkdir(parents=True, exist_ok=True)
        output.write_text(json.dumps(result, indent=2) + '\n')
        print(f'wrote {output}', file=sys.stderr)
    if result['missing_metrics']:
        print(f'missing at /v1/metrics: {", ".join(result["missing_metrics"])}', file=sys.stderr)
    if args.check_reads:
        found, limits = reads(result['phases']), json.loads(READ_LIMITS.read_text())['crowd']
        for name, count in found.items():
            print(f'{name}: {count:,.1f}, limit {limits.get(name, "none")}')
        over = over_limit(found, limits)
        if over:
            raise SystemExit(f'over the limit: {", ".join(over)}. docs/testing.md says how to change a limit.')
        return
    print(summary(result))


if __name__ == '__main__':
    main()
