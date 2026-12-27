"""Measure movement, combat and Native Host load during a player soak test."""

from collections import Counter
from itertools import cycle
import json
import math
from pathlib import Path
import re
from statistics import mean, median
from struct import pack
import threading
import time
from urllib.request import ProxyHandler, Request, build_opener

from paths.first_level import CAMP_ROAD, vermin
from paths.race_starts import STARTS, attack, visible
from unit_bench import delta, parse_metrics
from walk_client import Client, check


ZONES = ('human', 'orc', 'dwarf', 'night_elf', 'tauren', 'undead')


def fight(p):
    guid = vermin(p)
    if not guid or p.me[22] < .8 * p.me[28] or math.dist(p.point, p.points[guid]) > 35:
        return False
    p.approach(guid)
    if not p.fields.get(guid, {}).get(22):
        return False
    p.target(guid)
    p.send(0x141, pack('<Q', guid))
    if (0x143, pack('<QQ', p.guid, guid)) not in p.collect():
        return False
    attack(p, guid, [p.fields[guid].get(143, 0)])
    return True


def patrol(p, zone, stop, counts):
    home = p.point
    _, _, _, meeting, ground = STARTS[zone]
    outward = CAMP_ROAD if zone == 'human' else [point for point in (meeting, ground) if point]
    try:
        for dest in cycle([*outward, *reversed(outward[:-1]), home]):
            while not stop.is_set() and math.dist(p.point, dest) > .1:
                p.reset_trace()
                fraction = min(1, 15 / math.dist(p.point, dest))
                p.move(tuple(a + (b - a) * fraction for a, b in zip(p.point, dest)))
                check(p.me[22], 'dead')
                counts['legs'] += 1
                if visible(p):
                    counts['populated'] += 1
            if stop.is_set():
                break
            if zone == 'human' and dest == ground and fight(p):
                counts['kills'] += 1
    except (OSError, EOFError):
        counts['disconnects'] += 1
    except Exception as exc:
        counts[type(exc).__name__] += 1


def segment_sizes(replica):
    sizes = {p.name: p.stat().st_size for p in (replica/'clog').glob('*.stdb.log')}
    check(sizes, 'no segments')
    return sizes


def growth(before, after):
    check(max(before) in after, 'lost active segment')
    check(all(after[k] >= before[k] for k in before.keys() & after.keys()), 'segment shrank')
    return sum(size - before.get(key, 0) for key, size in after.items())


def passes(directory, start, end):
    durations, pairs = [], []
    previous = sweep = None
    for path in sorted(directory.glob('*.log')):
        if path.stat().st_mtime < start:
            continue
        with path.open('rb') as log:
            for line in log:
                if b'"tick_creatures"' not in line or not line.endswith(b'\n'):
                    continue
                row = json.loads(line)
                stamp = row['ts'] / 1e6
                if not start <= stamp <= end:
                    continue
                message = row['message']
                match = re.fullmatch(r'Timing span "sweep": ([\d.]+)(ns|µs|ms|s)', message)
                if match:
                    sweep = stamp - float(match[1]) * {'ns': 1e-9, 'µs': 1e-6, 'ms': .001, 's': 1}[match[2]]
                if not message.startswith('tick_creatures pass rows-visited:'):
                    continue
                part = re.search(r'scope=global\(slice (\d+)/(\d+).* cadence=(\w+)', message)
                if part and sweep is not None and sweep >= start:
                    index, slices = int(part[1]), int(part[2])
                    duration = round((stamp - sweep) * 1000, 3)
                    durations.append(duration)
                    # The Module profiles the first five seconds of each minute.
                    if previous:
                        last, prior, kind, cost = previous
                        if last // 60 == sweep // 60 and (prior + 1) % slices == index:
                            pairs.append((kind, cost, round((sweep - last) * 1000, 3)))
                    previous = sweep, index, part[3], duration
                sweep = None
    return durations, pairs


def scheduler_rows(pairs):
    rows = ['## Scheduled firings', '',
            'A gap ≥187.5 ms counts once against the preceding pass. The prediction uses the first',
            '125 ms boundary strictly after that pass, assuming it started on time. Only consecutive',
            'global slices within the same profile window contribute to either mean.', '',
            '| Preceding pass | Intervals | Skipped ≥1 slot | Predicted mean ms | Observed mean ms |',
            '|---|---:|---:|---:|---:|']
    for kind in ('All', 'Move', 'Proximity', 'Sense'):
        sample = [(duration, gap) for name, duration, gap in pairs if kind in ('All', name)]
        if not sample:
            rows.append(f'| {kind} | 0 | — | — | — |')
            continue
        skipped = sum(gap >= 187.5 for _, gap in sample)
        predicted = mean((math.floor(duration / 125) + 1) * 125 for duration, _ in sample)
        observed = mean(gap for _, gap in sample)
        rows.append(f'| {kind} | {len(sample)} | {skipped} | {predicted:.2f} | {observed:.2f} |')
    return rows


def metrics(realm, endpoint):
    url = f'http://{endpoint.host}:{endpoint.http_port}/v1/metrics'
    try:
        token = (realm/'.lyracore/native-owner-token').read_text().strip()
        request = Request(url, headers={'Authorization': f'Bearer {token}'})
        with build_opener(ProxyHandler({})).open(request, timeout=10) as response:
            return parse_metrics(response.read().decode())
    except (OSError, ValueError):
        return {}


def executor_rows(before, after):
    if not before or not after:
        return []
    wasm, total, calls = Counter(), Counter(), Counter()
    for (name, labels), value in delta(before, after).items():
        reducer = dict(labels).get('reducer')
        if not reducer:
            continue
        if name.removesuffix('_total') == 'reducer_wasm_time_usec':
            wasm[reducer] += value / 1e6
        if name == 'spacetime_reducer_plus_query_duration_sec_sum':
            total[reducer] += value
        if name == 'spacetime_reducer_plus_query_duration_sec_count':
            calls[reducer] += value
    if (calls['tick_creatures'] <= 0 or wasm['tick_creatures'] <= 0
            or any(value < 0 for group in (wasm, calls, total) for value in group.values())):
        return []
    rows = ['## Reducer execution', '', 'Counter differences include short calls. The two times overlap.',
            '', '| Reducer | Calls | Wasm seconds | Reducer plus query seconds |', '|---|---:|---:|---:|']
    for name in sorted(calls.keys() | wasm.keys(), key=lambda key: -wasm[key]):
        if calls[name] or wasm[name]:
            rows.append(f'| `{name}` | {calls[name]:.0f} | {wasm[name]:.6f} | {total[name]:.6f} |')
    return rows


def host_errors(log):
    errors = panics = 0
    for line in log:
        lower = line.lower()
        panics += bool(re.search(rb'\bpanic(?:ked|king)?\b', lower))
        errors += bool(b' ERROR ' in line or b'reducer' in lower and re.search(
            rb'\b(?:failed|failure|error|trapped|trap)\b', lower))
    return errors, panics


def timing(values):
    if len(values) < 2:
        return False, f'insufficient samples ({len(values)})'
    p95 = sorted(values)[math.ceil(.95 * len(values)) - 1]
    late = sum(v > 125 for v in values)
    return p95 <= 125, (f'{len(values)} samples, median {median(values):.2f} ms, p95 {p95:.2f} ms, '
                        f'{late / len(values):.2%} over 125 ms (p95 limit 125 ms)')


def positions(cli, players):
    where = ' OR '.join(f'guid = {p.guid}' for p in players)
    rows = cli('sql', f'SELECT guid,x,y,z FROM game_world_entity WHERE {where}')
    result = {}
    for line in rows.splitlines()[2:]:
        if line.strip():
            guid, x, y, z = line.split('|')
            result[int(guid)] = (float(x), float(y), float(z))
    return result


def host_log(realm):
    daily = sorted((realm/'.lyracore/logs/realm').glob('host.*.log'))
    return daily[-1] if daily else realm/'.lyracore/native-data/logs/spacetime-standalone.log'


def measure(realm, cli, endpoint, players, minutes, pid):
    root = realm/'.lyracore/native-data'
    replica = root/'replicas/1'
    stats = [Counter() for p in players]
    stop = threading.Event()
    threads = [threading.Thread(target=patrol, args=(p, ZONES[i % len(ZONES)], stop, stats[i]),
                                daemon=True) for i, p in enumerate(players)]
    rss = []
    moved = Counter()
    prior = positions(cli, players)
    check(len(prior) == len(players), 'incomplete login')
    missing = set()
    counters = metrics(realm, endpoint)
    before = segment_sizes(replica)
    path = host_log(realm)
    with path.open('rb') as log:
        log.seek(0, 2)
        start = time.time()
        clock = time.monotonic()
        try:
            for thread in threads:
                thread.start()
            next_check = clock + 10
            while True:
                check(int((root/'spacetime.pid').read_text()) == pid, 'Host changed')
                status = Path(f'/proc/{pid}/status').read_text()
                rss.append(int(re.search(r'VmRSS:\s+(\d+)', status)[1]) / 1024)
                now = time.monotonic()
                left = minutes * 60 - (now - clock)
                if left <= 0:
                    break
                if now >= next_check:
                    current = positions(cli, players)
                    missing.update(p.guid for p in players if p.guid not in current)
                    for guid in current.keys() & prior.keys():
                        moved[guid] += math.dist(current[guid], prior[guid]) >= 2
                    prior = current
                    next_check += 10
                time.sleep(min(2, left))
            elapsed = time.monotonic() - clock
            end = time.time()
            stop.set()
            rate = growth(before, segment_sizes(replica)) / elapsed / 1000
            check(path.samefile(f'/proc/self/fd/{log.fileno()}') and log.tell() <= path.stat().st_size,
                  'Host log rotated or truncated')
            executor = executor_rows(counters, metrics(realm, endpoint))
            errors, panics = host_errors(log)
        finally:
            stop.set()
            deadline = time.monotonic() + 30
            for thread in threads:
                thread.join(max(0, deadline - time.monotonic()))
    durations, pairs = passes(replica/'module_logs', start, end)
    totals = sum(stats, Counter())
    failures = {k: v for k, v in totals.items() if k not in ('legs', 'kills', 'populated', 'disconnects')}
    stalled = sum(t.is_alive() for t in threads)
    active = sum(n >= minutes * 3 for n in moved.values())
    populated = sum(c['populated'] > 0 for c in stats)
    fighters = sum(c['kills'] > 0 for c in stats)
    n = len(players)
    return {
        'Patrols': (not failures and not stalled,
                    f'{n} players, {elapsed:.1f} s, {failures or 0} failures, {stalled} stalled'),
        'World presence': (not missing, f'{len(missing)} players missing from samples (limit 0)'),
        'Movement': (active == populated == n, f'{active}/{n} moved ≥2 units at least 3 times/min on average, '
                     f'{populated}/{n} saw creatures'),
        'Combat': (fighters > 0, f'{fighters} players finished {totals["kills"]} fights (minimum 1)'),
        'Global pass duration': timing(durations),
        'Global firing interval': timing([gap for _, _, gap in pairs]),
        'Reducer counters': (bool(executor), 'see execution table' if executor else 'missing or reset'),
        'Host RSS': (max(rss) <= 4096, f'median {median(rss):.1f}, peak {max(rss):.1f} MiB (limit 4096)'),
        'Commit log': (0 < rate <= .15 * 903.7, f'{rate:.2f} kB/s (positive, ≤135.555)'),
        'Host errors or reducer failures': (errors == 0, f'{errors} lines (limit 0)'),
        'Host panics': (panics == 0, f'{panics} lines (limit 0)'),
        'Disconnects or socket timeouts': (not totals['disconnects'], f'{totals["disconnects"]} (limit 0)'),
    }, scheduler_rows(pairs) + [''] + executor


def run(realm, cli, endpoint, credentials, minutes, pid):
    players = []
    try:
        for i, (user, password) in enumerate(credentials):
            p = Client(endpoint, user, password)
            players.append(p)
            p.logon()
            race, world, *_ = STARTS[ZONES[i % len(ZONES)]]
            p.create(race, 1)
            p.enter()
            check(p.map == world, 'unexpected map')
        return measure(realm, cli, endpoint, players, minutes, pid)
    finally:
        for p in players:
            p.close()
