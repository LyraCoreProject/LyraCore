from host import Host
from pathlib import Path
import client_limits
import re

with Host(str(Path('ec5fa5d41/spacetimedb-standalone').resolve()), 'module/lyracore_module.wasm', seeded=True) as host:
    request = host.request
    samples = []
    def measured(path, *args, **kwargs):
        data = request(path, *args, **kwargs)
        if path == '/v1/metrics':
            samples.append(True)
            if len(samples)==2:
                data, n = re.subn(rb'(?m)^(spacetime_reducer_plus_query_duration_sec_count\{[^\n]*reducer="native_world_receive"[^\n]*\} )(\d+)$',
                                  lambda m:m[1] + str(int(m[2])+500).encode(), data)
                assert n == 1, n
        return data
    host.request = measured
    try:
        client_limits.check(host)
    except AssertionError as exc:
        assert exc.args and isinstance(exc.args[0],dict),exc
        rate = exc.args[0]['request']['handled_per_second']
        assert rate >= 290, rate
        print("SIMULATED over-limit calls rejected",rate)
    else:
        raise AssertionError('simulated 500 extra completed calls went unnoticed')
