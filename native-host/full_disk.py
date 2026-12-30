#!/usr/bin/env python3
"""Fills a small volume under a Disposable Host. Checks that the Host warns while it still runs, that the
full disk stops it, and that it starts again when there is space. Needs Linux, and no root access."""
import argparse
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile

import retention
from host import CACHE_ENV, MODULE, Host

VOLUME_BYTES = 1 << 30
SEGMENT_BYTES = 33554432
WARNING = r'is low on disk space: (\d+) MiB free, (\d+) MiB needed'
INSIDE = 'LYRACORE_FULL_DISK_NAMESPACE'


class SmallVolumeHost(Host):
    """A Host whose data directory is a volume of its own. Its log and compiled Modules are outside."""

    def share_compile_cache(self):
        mount(self.data)
        super().share_compile_cache()

    def __exit__(self, *error):
        self.stop()
        subprocess.run(['umount', str(self.data)], stderr=subprocess.DEVNULL)
        super().__exit__(*error)


def mount(directory):
    subprocess.run(['mount', '-t', 'tmpfs', '-o', f'size={VOLUME_BYTES}', 'tmpfs', str(directory)], check=True)


def free_bytes(host):
    stat = os.statvfs(host.data)
    return stat.f_bavail * stat.f_frsize


def fill(ballast, size):
    with ballast.open('ab') as file:
        os.posix_fallocate(file.fileno(), file.tell(), size)


def check(host):
    host.account('FULLDISK')
    retention.rotate_log(host, 40)
    snapshots, _ = retention.shortened_history(host)
    snapshot_bytes = sum(path.stat().st_size for path in snapshots[-1].rglob('*') if path.is_file())
    assert not re.search(WARNING, host.log_text()), 'the Host warned while the volume had space'

    ballast = host.data / 'ballast'
    next_round = snapshot_bytes + SEGMENT_BYTES
    assert free_bytes(host) > 2 * next_round, 'the volume is too small for this Module'
    host.restart(lambda: fill(ballast, free_bytes(host) - next_round * 3 // 2))
    free, needed = host.wait_until(lambda: re.search(WARNING, host.log_text()), 'the Host did not warn').groups()
    assert int(free) < int(needed)
    assert host.answers(), 'the Host stopped before the disk was full'
    print(f'The Host warned at {free} MiB free, with {needed} MiB needed')

    def write_until_stopped():
        try:
            if free_bytes(host):
                fill(ballast, free_bytes(host))
            host.call('native_set_world_settings', ['Full disk', True, 1, False])
        except (OSError, RuntimeError):
            pass
        # With native rules, a supervisor starts the Host again until there is space.
        return host.process.poll() is not None or 'Native watchdog: Host' in host.log_text()

    host.wait_until(write_until_stopped, 'the Host still ran on a full disk', timeout=120)
    print('The full disk stopped the Host:\n' + '\n'.join(host.log_text().splitlines()[-5:]))

    host.restart(ballast.unlink)
    assert host.rows("SELECT id FROM game_account WHERE username = 'FULLDISK'"), 'the restart lost an Account'
    print('PASS full-disk')


def enter_namespace():
    """Runs this script again where it may mount a volume that no other process sees."""
    command = ['unshare', '--user', '--map-root-user', '--mount']
    if subprocess.run([*command, 'mount', '-t', 'tmpfs', 'tmpfs', '/mnt'], stderr=subprocess.DEVNULL).returncode:
        sys.exit('This system does not let a user mount a volume in a user namespace. On Ubuntu 24.04, first run '
                 '`sudo sysctl -w kernel.apparmor_restrict_unprivileged_userns=0`.')
    os.execvpe('unshare', [*command, sys.executable, *sys.argv], dict(os.environ, **{INSIDE: '1'}))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--host', type=Path, required=True, help='spacetimedb-standalone built by prepare-host.py')
    parser.add_argument('--module', type=Path, default=MODULE)
    args = parser.parse_args()
    if INSIDE not in os.environ:
        enter_namespace()
    with tempfile.TemporaryDirectory(prefix='lyracore-full-disk-cache-') as cache:
        os.environ.setdefault(CACHE_ENV, cache)
        with SmallVolumeHost(args.host, args.module, seeded=True, config=retention.CONFIG) as host:
            check(host)


if __name__ == '__main__':
    main()
