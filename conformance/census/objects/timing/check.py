"""Check disclosed object timings independently on each recorded clock."""
import csv
import json
from pathlib import Path
import tomllib

HERE = Path(__file__).resolve().parent
UPDATE = 100
OBSERVATION = 100


def within(value, low, high):
    return value is not None and max(0, low - OBSERVATION) <= value <= high + OBSERVATION


def packets(path):
    return [p for p in json.loads(path.read_text())['packets'] if p['checkpoint'] != 'opening']


def intervals(trace, scenario):
    steps = tomllib.loads(scenario.read_text())['steps']
    offset = 0
    events = {}
    for step in steps:
        phase = step['id']
        group = [p for p in trace if p['checkpoint'] == phase]
        for packet in group:
            events.setdefault((phase, packet['opcode']), []).append(offset + packet['received_after_ms'])
        offset += step['checkpoint']['window_ms']
    return events


def check(trace, scenario, *, reset_seconds=None, despawn_seconds=None, trap_ms=None):
    events = intervals(trace, scenario)
    if reset_seconds is None and scenario.stem == 'census_object_176562':
        reset_seconds = 3
    if not events:
        return [('empty', None, 0, 0)]
    rows = []
    for phase in dict.fromkeys(p['checkpoint'] for p in trace):
        group = [p for p in trace if p['checkpoint'] == phase]
        by_opcode = {}
        for packet in group:
            by_opcode.setdefault(packet['opcode'], []).append(packet['received_after_ms'])
        if phase == 'sit':
            for op in (669, 199):
                rows.append((f'seat {op}', by_opcode.get(op, [None])[0], 0, UPDATE))
            anchor = by_opcode.get(199, [None])[0]
            for op in (504, 169):
                end = by_opcode.get(op, [None])[-1]
                rows.append((f'seat follow-up {op}', None if end is None or anchor is None else end-anchor, 0, 2*UPDATE))
        elif phase in ('join', 'leave'):
            rows.append(('queue '+phase, by_opcode.get(661, [None])[0], 0, 1000+UPDATE))
        elif phase == 'approach' and trap_ms is not None:
            rows.append(('trap', by_opcode.get(306, [None])[0], trap_ms, trap_ms+UPDATE))
        elif phase == 'open' and despawn_seconds is not None:
            rows.append(('activate', by_opcode.get(169, [None])[0], 0, UPDATE))
        elif phase == 'reset':
            rows.append(('query', by_opcode.get(81, [None])[0], 0, UPDATE))
        elif 305 in by_opcode:
            start, = [p for p in group if p['opcode'] == 305]
            duration = start['fields']['duration']['value']
            rows.append(('cast start', by_opcode[305][0], 0, UPDATE))
            for op in (306, 304):
                end = by_opcode.get(op, [None])[0]
                rows.append((f'cast {op}', None if end is None else end-by_opcode[305][0],
                             max(0, duration-UPDATE), duration+UPDATE))
        else:
            direct = [p['received_after_ms'] for p in group if p['opcode'] != 169]
            first = min(direct or by_opcode[169])
            rows.append((phase, first, 0, UPDATE))
            for receipt in direct:
                rows.append((phase+' reply', receipt, 0, UPDATE))
            if 169 in by_opcode:
                rows.append((phase+' update', abs(by_opcode[169][-1]-first), 0, UPDATE))
    for phase, delay, end_phase, ops, label, ticks in (
        ('activate', reset_seconds, 'reset', (533, 169), 'door reset', 1),
        ('open', despawn_seconds, 'open', (533, 170), 'despawn', 2),
    ):
        if delay is None:
            continue
        start = events.get((phase,169),[None])[0]
        for op in ops:
            end = events.get((end_phase,op),[None])[0]
            elapsed = None if start is None or end is None else end-start
            rows.append((f'{label} {op}', elapsed, delay*1000, (delay+1)*1000+ticks*UPDATE))
    return rows


def accepted(rows):
    return bool(rows) and all(within(t, lo, hi) for _, t, lo, hi in rows)


def practice(root, destination, replay=None):
    with (HERE.parent/'practice/003acadd3/results.tsv').open() as f:
        matches = [r['entry'] for r in csv.DictReader(f, delimiter='\t')
                   if r['differences']=='0' and r['properties']=='0']
    assert len(matches)==66
    with destination.open('w') as f:
        writer = csv.writer(f, delimiter='\t', lineterminator='\n')
        writer.writerow(['entry','reference','candidate','checks','unresolved'])
        for entry in matches:
            name = 'census_object_'+entry
            scenario = root/'cases'/(name+'.toml')
            rows = check(packets(root/'traces'/(name+'.json')),scenario)
            actual = replay/(name+'.packets.json') if replay else None
            candidate = check(packets(actual),scenario) if actual and actual.exists() else []
            if candidate and [r[0] for r in rows] != [r[0] for r in candidate]:
                candidate.append(('missing or extra anchors', None, 0, 0))
            writer.writerow([entry,accepted(rows),accepted(candidate) if candidate else 'missing',
                             len(rows),[r for r in rows+candidate if not within(*r[1:])]])
