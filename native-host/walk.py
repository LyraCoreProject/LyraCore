"""Play paths against a running build 5875 Realm."""

import argparse
import importlib
import json
import os
from pathlib import Path
import signal
import time

from walk_client import Client


def expired(*_):
    raise TimeoutError('step deadline')


class Walk:
    def __init__(self, path, args, rows):
        self.path = path
        self.rows = rows
        self.results = {}
        self.timeout = args.timeout
        self.clients = [Client(args, name, password) for name, password in args.credentials]
        self.player = self.clients[0]

    def step(self, name, expected, play, *, needs=(), timeout=None, assisted=False):
        if name in self.results:
            raise ValueError(f'duplicate step {name}')
        missing = [key for key in needs if self.results[key] not in ('pass', 'assisted-pass')]
        started = time.monotonic()
        result = 'blocked'
        actual = 'requires ' + ', '.join(missing)
        for client in self.clients:
            client.reset_trace()
        if not missing:
            try:
                signal.setitimer(signal.ITIMER_REAL, timeout or self.timeout)
                actual = play()
                actual = str(actual) if actual is not None else self.trace()
                result = 'assisted-pass' if assisted or any(c.assisted for c in self.clients) else 'pass'
            except Exception as error:
                result = 'fail'
                prefix = 'assisted attempt, ' if assisted or any(c.assisted for c in self.clients) else ''
                actual = f'{prefix}{type(error).__name__} {error} ({self.trace()})'
            finally:
                signal.setitimer(signal.ITIMER_REAL, 0)
        elapsed = round(1000 * (time.monotonic() - started)) if not missing else 0
        self.results[name] = result
        self.rows.append(dict(path=self.path, step=name, result=result, expected=expected,
                              actual=actual, elapsed_ms=elapsed))
        print(f'{self.path}.{name} {result} {actual}', flush=True)

    def trace(self):
        return ' / '.join(c.trace() for c in self.clients if c.events or c.pending) or 'no replies'

    def close(self):
        for client in self.clients:
            client.close()


def write_report(folder, rows):
    folder.mkdir(parents=True, exist_ok=True)
    (folder / 'walk.json').write_text(json.dumps(rows, indent=2) + '\n')
    lines = ['| Path | Step | Result | Expected | Observed | ms |', '|---|---|---|---|---|---:|']
    for row in rows:
        cells = [str(value).replace('|', r'\|').replace('\n', ' ') for value in row.values()]
        lines.append('| ' + ' | '.join(cells) + ' |')
    (folder / 'walk.md').write_text('\n'.join(lines) + '\n')


def exclusive_paths(paths):
    """Return each path that needs a Realm to itself, with its reason."""
    exclusive = {}
    for path in paths:
        module = importlib.import_module(f'paths.{path}')
        if reason := getattr(module, 'EXCLUSIVE', None):
            exclusive[path] = reason
    return exclusive


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    available = sorted(p.stem for p in Path(__file__).with_name('paths').glob('[a-z]*.py'))
    parser.add_argument('--host', required=True)
    parser.add_argument('--logon-port', required=True, type=int)
    parser.add_argument('--port', required=True, type=int, help='World port')
    parser.add_argument('--paths', default=','.join(available), help=', '.join(available))
    parser.add_argument('--accounts', required=True, help='comma-separated names, passwords in WALK_PASSWORDS')
    parser.add_argument('--timeout', type=int, default=20)
    parser.add_argument('--report', required=True, type=Path)
    args = parser.parse_args()
    paths = args.paths.split(',')
    names = args.accounts.upper().split(',')
    passwords = os.getenv('WALK_PASSWORDS', '').split(',')
    if not __debug__ or args.timeout <= 0:
        parser.error('run without -O and with a positive timeout')
    if not set(paths) <= set(available):
        parser.error(f'choose paths from {available}')
    if not all(names) or len(set(names)) != len(names):
        parser.error('supply distinct account names')
    if not all(passwords) or len(names) != len(passwords):
        parser.error('set WALK_PASSWORDS to one comma-separated password per account')
    args.credentials = list(zip(names, passwords))
    signal.signal(signal.SIGALRM, expired)
    rows = []
    for path in paths:
        walk = Walk(path, args, rows)
        try:
            importlib.import_module(f'paths.{path}').run(walk)
            if not walk.results:
                raise ValueError('empty path')
        except Exception as error:
            rows.append(dict(path=path, step='script', result='fail', expected='path runs',
                             actual=f'{type(error).__name__} {error}', elapsed_ms=0))
        finally:
            walk.close()
        write_report(args.report, rows)
    return int(any(row['result'] == 'fail' for row in rows))


if __name__ == '__main__':
    raise SystemExit(main())
