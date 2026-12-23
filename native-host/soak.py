"""Moving-player soak for the candidate walk launcher."""

from collections import Counter
from itertools import cycle
import json
import math
from pathlib import Path
import re
from statistics import median
from struct import pack
import threading
import time

from paths.first_level import CAMP_ROAD, vermin
from paths.race_starts import STARTS, attack, visible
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
    durations, intervals = [], []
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
                part = re.search(r'scope=global\(slice (\d+)/(\d+)', message)
                if part and sweep is not None and sweep >= start:
                    index, slices = map(int, part.groups())
                    durations.append((stamp - sweep) * 1000)
                    # The Module profiles the first five seconds of each minute.
                    if previous:
                        last, prior = previous
                        if last // 60 == sweep // 60 and (prior + 1) % slices == index:
                            intervals.append((sweep - last) * 1000)
                    previous = sweep, index
                sweep = None
    return durations, intervals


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


def measure(realm, cli, players, minutes, pid):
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
    before = segment_sizes(replica)
    path = root/'logs/spacetime-standalone.log'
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
            errors, panics = host_errors(log)
        finally:
            stop.set()
            deadline = time.monotonic() + 30
            for thread in threads:
                thread.join(max(0, deadline - time.monotonic()))
    durations, intervals = passes(replica/'module_logs', start, end)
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
        'Global firing interval': timing(intervals),
        'Host RSS': (max(rss) <= 4096, f'median {median(rss):.1f}, peak {max(rss):.1f} MiB (limit 4096)'),
        'Commit log': (0 < rate <= .15 * 903.7, f'{rate:.2f} kB/s (positive, ≤135.555)'),
        'Host errors or reducer failures': (errors == 0, f'{errors} lines (limit 0)'),
        'Host panics': (panics == 0, f'{panics} lines (limit 0)'),
        'Disconnects or socket timeouts': (not totals['disconnects'], f'{totals["disconnects"]} (limit 0)'),
    }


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
        return measure(realm, cli, players, minutes, pid)
    finally:
        for p in players:
            p.close()
