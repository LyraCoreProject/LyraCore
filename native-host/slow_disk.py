"""On a disk whose every sync takes 40 ms, the schedules of two Shards keep their times, and neither a stop
nor a kill in the middle of a sync loses what the Host has confirmed."""

import json
import os
from pathlib import Path
import signal
import subprocess
import sys
import threading
import time

from unit_bench import parse_metrics, total

SYNC = '''
#include <dlfcn.h>
#include <unistd.h>
static int slow(const char *name, int file) {
    usleep(40000);
    return ((int (*)(int))dlsym(RTLD_NEXT, name))(file);
}
int fsync(int file) { return slow("fsync", file); }
int fdatasync(int file) { return slow("fdatasync", file); }
'''
WATCH_SECONDS = 5
DELAY = 'spacetime_scheduled_function_delay_seconds'
# A schedule that waits for a sync starts its calls 20 ms late on average.
ON_TIME = '0.01'


def check(host):
    if sys.platform != 'linux':
        print('SKIP the slow disk: needs LD_PRELOAD')
        return
    shards = (host.database, host.add_database(guid_base=1_000_000_000))
    library = Path(host.directory.name) / 'slow_sync.so'
    subprocess.run(['cc', '-shared', '-fPIC', '-D_GNU_SOURCE', '-xc', '-', '-o', str(library)], input=SYNC, text=True, check=True)
    os.environ['LD_PRELOAD'] = str(library)
    try:
        host.restart()
        jobs = [thread for thread in Path(f'/proc/{host.pid}/task').iterdir() if (thread / 'comm').read_text() == 'jobs\n']
        assert len(jobs) == 1, f'{len(jobs)} threads for the small jobs of two Shards'
        savers = [Saver(host, shard) for shard in shards]
        check_schedules(host, shards)
        for signalled in (signal.SIGTERM, signal.SIGKILL):
            check_end(host, savers, signalled)
            savers = [Saver(host, shard) for shard in shards]
    finally:
        del os.environ['LD_PRELOAD']
        # This ends the threads that save, too.
        host.restart()


class Saver:
    """Saves the next number in one Shard as soon as the last one is confirmed, so its disk never rests."""

    def __init__(self, host, shard):
        self.host, self.shard = host, shard
        self.confirmed, self.sent = None, None
        self.thread = threading.Thread(target=self.save, daemon=True)
        self.thread.start()

    def save(self):
        number = 0
        try:
            while True:
                number += 1
                self.sent = f'Number {number}'
                self.host.request(f'/v1/database/{self.shard}/call/native_set_world_settings?confirmed=true',
                    json.dumps([self.sent, True, 1, False]).encode(), 'POST')
                self.confirmed = self.sent
        except (OSError, RuntimeError):
            pass  # The Host is gone.


def check_schedules(host, shards):
    names = {shard: host.identity(shard)['__identity__'].removeprefix('0x') for shard in shards}

    def calls(shard):
        """The scheduled calls of this Shard so far, and those among them that started on time."""
        samples = parse_metrics(host.request('/v1/metrics').decode())
        return total(samples, f'{DELAY}_count', names[shard]), total(samples, f'{DELAY}_bucket', names[shard], le=ON_TIME)

    before = {shard: calls(shard) for shard in shards}
    time.sleep(WATCH_SECONDS)
    for shard in shards:
        started, on_time = (now - then for now, then in zip(calls(shard), before[shard]))
        print(f'{on_time:.0f} of {started:.0f} scheduled calls started within 10 ms', flush=True)
        assert started > WATCH_SECONDS and on_time > 0.8 * started, 'the schedule waited for the disk'


def check_end(host, savers, signalled):
    for saver in savers:
        host.wait_until(lambda: saver.confirmed, 'the Host confirmed nothing')
    if signalled == signal.SIGTERM:
        host.process.terminate()
        host.process.wait(timeout=20)
        assert host.process.returncode == 0, 'the stop did not save every Shard'
    else:
        host.kill()
    for saver in savers:
        saver.thread.join()
    host.restart()
    for saver in savers:
        [[motd]] = host.rows('SELECT motd FROM game_native_world_settings', saver.shard)
        assert motd in (saver.confirmed, saver.sent), f'{signalled.name}: {motd}, but {saver.confirmed} was confirmed'
