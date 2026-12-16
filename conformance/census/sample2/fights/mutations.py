"""Run on an established walk → stop → ordinary run control with stable speed."""
import copy
from fight_motion import duration, inspect, point


def check(rows, case, player, entry):
    params = case, player, entry
    errors, unknown, _ = inspect(rows, *params)
    assert not errors and not unknown
    assert [f["kind"] for _, _, op, f in rows if op == 221] == [0, 1, 0]
    examples = {}
    i=max(i for i,r in enumerate(rows) if r[2]==221)
    for cause in ('late chase','speed','endpoint','missing stop','uncaused segment'):
        trial=copy.deepcopy(rows);s,t,o,f=trial[i]
        if cause=='late chase':trial[i]=(s,t+250,o,f)
        if cause=='speed':f['duration']*=2
        if cause=='endpoint':
            f['destination']['x']+=2
            f['duration']=duration(point(f['position']),point(f['destination']),next(obj['movement']['run_speed'] for _,_,op,fields in rows if op==169 for obj in fields['objects'] if obj.get('guid')==f['guid'] and 'movement' in obj))
        if cause=='missing stop':trial=[r for r in trial if r[2]!=221 or r[3]['kind']!=1]
        if cause=='uncaused segment':trial.insert(i+1,trial[i])
        examples[cause]=sorted(inspect(trial,*params)[0])
    assert all(result == [cause] for cause, result in examples.items())
    return examples
