from host import Host
import client_limits
from pathlib import Path
import sys, threading, time

def exercise(revision):
    released = threading.Event()
    blocked = threading.Event()
    with Host(str(Path(revision, 'spacetimedb-standalone').resolve()), 'module/lyracore_module.wasm', seeded=True) as host:
        enter, request = host.enter_world, host.request
        def wrapped(name, *args, **kwargs):
            client = enter(name, *args, **kwargs)
            if name != 'Asker':
                return client
            count = 0
            read = client.read
            def paused_read():
                nonlocal count
                if count == 840:
                    blocked.set()
                    assert released.wait(timeout=6)
                packet = read()
                if packet[0] == client_limits.PONG:
                    count += 1
                return packet
            client.read = paused_read
            return client
        def measured(path, *args, **kwargs):
            data = request(path, *args, **kwargs)
            if path == '/v1/metrics' and not released.is_set():
                assert blocked.is_set()
                released.set()
            return data
        host.enter_world, host.request = wrapped, measured
        client_limits.check(host)
        assert released.is_set()
        host.reset()
    print('FIXED',revision,'passed paused at 840',flush=True)
for rev in sys.argv[1:]:
    exercise(rev)
