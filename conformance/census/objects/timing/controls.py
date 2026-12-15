"""Use both reference sessions and the saved candidate. No reference selection."""
from copy import deepcopy
import csv
from pathlib import Path
import sys

from check import HERE, accepted, check, packets, practice, within


def cooldown(trace):
    first = [p for p in trace if p['checkpoint'] == 'rank_one' and p['opcode'] == 306]
    retry = [p for p in trace if p['checkpoint'] == 'rank_two_not_ready']
    if len(first) != 1 or [p['opcode'] for p in retry] != [304]:
        return False
    elapsed = 1900 + retry[0]['received_after_ms'] - first[0]['received_after_ms']
    return (1500 < elapsed < 25000 and retry[0]['fields']['reason']['value'] == 60
            and within(retry[0]['received_after_ms'], 0, 100))


def negative(trace, phase, op, delays, judge):
    for delay in (*delays, None):
        changed = deepcopy(trace)
        packet, = [p for p in changed if p['opcode'] == op and p['checkpoint'] == phase]
        if delay is None:
            changed.remove(packet)
        else:
            packet['received_after_ms'] = delay
        if judge(changed):
            raise AssertionError((phase, op, delay))
    return len(delays)+1


def run():
    sys.path.insert(0, str(Path('obj2').resolve()))
    from detail import actual, key, p, cases

    proof = []
    rejected = 0
    for i in [*range(1,9),23,28,29,30,44,48,50,*range(86,93)]:
        name = key(i)
        scenario = p/'cases'/(name+'.toml')
        template = cases[i]['template']
        args = {}
        if i in (28,29,30):
            args['reset_seconds'] = template['data2'] >> 16
        if i == 44:
            args['despawn_seconds'] = template['data3'] >> 16
        if i == 23:
            # First 200 ms movement sample within radius plus the two bounding radii.
            limit = template['data2'] + 0.389 + 0.306
            args['trap_ms'] = next(t for t in range(0,2501,200) if 10-4*t/1000 < limit)
        files = [p/'references'/(name+suffix+'.json') for suffix in ('.first','.repeat')]
        files.append(actual(i)/(name+'.packets.json'))
        for label, path in zip(('first','repeat','candidate'), files):
            trace = packets(path)
            rows = check(trace, scenario, **args)
            for event, ms, low, high in rows:
                proof.append([i,label,event,ms,low,high,within(ms,low,high)])
            if label != 'candidate':
                assert accepted(rows), (i,rows)
            if label == 'first' and i in (28,44,23):
                phase, op, delays = {28:('reset',533,[100,2900]),44:('open',170,[1000,5600]),
                                     23:('approach',306,[1000,3000])}[i]
                rejected += negative(trace, phase, op, delays, lambda t: accepted(check(t,scenario,**args)))
    trace = packets(Path('obj2/wire7/traces/frost_nova_shared_cooldown.json'))
    assert cooldown(trace)
    rejected += negative(trace,'rank_two_not_ready',304,[401,24000],cooldown)
    wrong = deepcopy(trace)
    wrong[-1]['opcode'] = 306
    assert not cooldown(wrong)
    with (HERE/'controls.tsv').open('w') as f:
        writer = csv.writer(f, delimiter='\t', lineterminator='\n')
        writer.writerow(['control','clock','event','ms','low','high','within_tolerance'])
        writer.writerows(proof)
    print('Rejected',rejected+1,'mutations')
    practice(Path('objects'), HERE/'practice.tsv', Path(sys.argv[1]) if len(sys.argv)>1 else None)


if __name__ == '__main__':
    run()
