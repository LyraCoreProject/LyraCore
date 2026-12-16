"""Count creature white swings. Use the same denominators on all sides."""
import math
import random

METRICS = ('hit','miss','dodge','parry','crit','damage','gap_ms')

def totals(events, actor, victim):
    sums = dict.fromkeys(METRICS,0)
    last = {}
    count = gaps = 0
    for stamp,op,f in events:
        if op != 330 or f['attacker'] != actor or f['victim'] != victim or f['spell']:
            continue
        count += 1
        state,flags = f['victim_state'],f['hit_info']
        if flags & 16:
            sums['miss'] += 1
        elif state in (2,3):
            sums['dodge' if state == 2 else 'parry'] += 1
        elif flags & 128:
            sums['crit'] += 1
        elif state == 1 and not flags & (0x800 | 0x4000 | 0x8000):
            sums['hit'] += 1
        sums['damage'] += f['damage']
        hand = flags & 4
        if stamp is not None and last.get(hand) is not None:
            delta = stamp-last[hand]
            if delta<0:raise ValueError('nonmonotonic clock')
            sums['gap_ms'] += delta
            gaps += 1
        last[hand]=stamp
    return {k:(v,gaps if k=='gap_ms' else count) for k,v in sums.items()}

def compare(pairs, draws=19999):
    """Swap whole matched cases, retaining both histories and within-fight correlation."""
    result = {}
    for key in METRICS:
        records = [(a[key],b[key]) for a,b in pairs]
        a,b,c,d=[sum(t) for t in zip(*(x+y for x,y in records))]
        row={'reference':(a,b),'candidate':(c,d)}
        result[key]=row
        if not b or not d:
            row['unchecked']=True
            continue
        rng=random.Random(5875)
        # Ratio of totals. Enumerate small samples exactly.
        extreme=0
        n=len(records)
        exact=n<=14
        count=(1<<n) if exact else draws
        for i in range(count):
            mask=i if exact else rng.getrandbits(n)
            aa=bb=0
            for j,pair in enumerate(records):
                x,y=pair[(mask>>j)&1]
                aa+=x;bb+=y
            cc,dd=a+c-aa,b+d-bb
            if not bb or not dd or abs(aa*dd-bb*cc)*b*d>=abs(a*d-b*c)*bb*dd:
                extreme+=1
        p=extreme/count if exact else (extreme+1)/(count+1)
        row.update(p=p,flag=p<=.05/len(METRICS))
    return result


def combine(histories):
    if len(histories) != 2:
        raise ValueError('require both indexed histories')
    return {name: tuple(map(sum, zip(*(item[name] for item in histories)))) for name in METRICS}


def sample(cases):
    """One item per case, with two reference and two candidate count dictionaries."""
    matched = [(combine(refs),combine(candidates)) for refs,candidates in cases]
    if not matched:
        raise ValueError('no cases')
    return compare(matched)
