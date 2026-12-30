"""Exercise the unchanged test while observing Host completions, with a controllable reader pause."""
import json, sys, time, threading
from pathlib import Path
from host import Host
from unit_bench import DURATION, parse_metrics
import os

def sample(host, normal):
    begin = time.monotonic()
    data = host.request('/v1/metrics')
    end = time.monotonic()
    viewer = len(normal.answers)
    prefix = (DURATION + '_count{').encode()
    rows = parse_metrics(b'\n'.join(line for line in data.splitlines() if line.startswith(prefix)).decode())
    by_name = {dict(labels)['reducer']: int(count) for (name, labels), count in rows.items()}
    receive = by_name['native_world_receive']
    move = by_name.get('native_world_motion', 0)
    return ((begin + end) / 2, receive, move, viewer, round((end-begin)*1000,3))

def record(limit, burst, slowed, started, ended, pongs, first, last, handled):
    dt, recv, move, viewer, _ = [b-a for a,b in zip(first,last)]
    count = recv - viewer if limit == 'request' else move
    early = sum(t <= started for t in pongs)
    row = dict(case=limit, read=handled, elapsed=round(ended-started,4), read_rate=round(handled/(ended-started),2),
        read_before=early, host_calls=recv, moves=move, normal=viewer, host_interval=round(dt,4), host_rate=round(count/dt,2),
        excess=handled-count, sample_ms=[first[4],last[4]], quiet_before=len(burst), normal_ms=round(1000*max(a.seconds for a in slowed),3))
    print('OBS',json.dumps(row),flush=True)
    assert 0 < count / dt <= 250, row

def experiment(path, mode):
    pause = threading.Event()
    old = Path('original.py').read_text()
    old = old.replace('                    pongs.append(time.monotonic())','''                    pongs.append(time.monotonic())
                    if mode == 'paused' and len(pongs)==840:
                        pause.wait(timeout=6)''')
    old = old.replace('                slowed = normal.watch(FLOOD_SECONDS)', '''                first = sample(host, normal)
                pause.set()
                slowed = normal.watch(FLOOD_SECONDS)
                last = sample(host, normal)''')
    old = old.replace('            assert 0 < per_second <= PER_SECOND * 1.25, result', '''            record(limit, burst, slowed, started, ended, pongs, first, last, handled)''')
    ns = dict(mode=mode, sample=sample, pause=pause, record=record)
    exec(compile(old, 'original.py', 'exec'), ns)
    with Host(path, 'module/lyracore_module.wasm', seeded=True) as host:
        ns['check'](host)

for index in range(int(sys.argv[1])):
    for rev in (sys.argv[3:] if index % 2 == 0 else sys.argv[3:][::-1]):
        print('RUN',index,rev,sys.argv[2],time.strftime('%T'),flush=True)
        experiment(str(Path(rev,'spacetimedb-standalone').resolve()),sys.argv[2])
