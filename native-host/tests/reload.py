"""Exercise whole Development reload against a disposable loopback Host."""
from concurrent.futures import ThreadPoolExecutor
from hashlib import sha256
import json
import os
from pathlib import Path
import shutil
import signal
from statistics import median
import subprocess
import sys
import tempfile
import threading
import time
import uuid

from life import HERE, Shard, refused
from unit_bench import parse_metrics
from volatile_tables import read_text, subscribe


def route(host):
    return f'/v1/database/{host.database}/native/reload'


def images(bindings, target, root):
    sample = root / 'sample'
    shutil.copytree(bindings / 'tests/native-module', sample, ignore=shutil.ignore_patterns('target'))
    for name in ('query', 'reload'):
        subprocess.run(['git', 'apply', HERE / (name + '.patch')], cwd=sample, check=True,
                       env=dict(os.environ, GIT_CEILING_DIRECTORIES=str(root)))
    shutil.copyfile(HERE / 'query.rs', sample / 'src/query.rs')
    handles = sample / 'examples/handles.rs'
    forget = 'REMEMBERED.set(false);\n'
    rules = handles.read_text()
    assert forget in rules
    rules = rules.replace(forget, forget + '    eprintln!("the rules forget");\n', 1)
    handles.write_text(rules + (HERE / 'reload.rs').read_text())
    manifest = sample / 'Cargo.toml'
    manifest.write_text(manifest.read_text().replace('path = "../.."', f'path = "{bindings}"')
                        + '\n[features]\nmore = []\n')
    platform = next(line.split()[1] for line in subprocess.check_output(
        ['rustc', '-vV'], text=True).splitlines() if line.startswith('host:'))
    suffix = '.dylib' if sys.platform == 'darwin' else '.so'
    result = {}
    for variant in ('first', 'second', 'slow', 'abi', 'layout', 'panic', 'lost', 'kill', 'append', 'fewer', 'handles'):
        if variant in ('fewer', 'handles'):
            more = ['--features', 'more'] if variant == 'handles' else []
            subprocess.run(['cargo', 'build', '--quiet', '--release', '--example', 'handles', *more],
                           cwd=sample, check=True)
            image = target.parent / 'release/examples' / ('libhandles' + suffix)
        elif variant == 'abi':
            subprocess.run(['cargo', 'build', '--quiet', '--example', 'wrong_version'], cwd=sample, check=True)
            image = target / 'examples' / ('libwrong_version' + suffix)
        else:
            subprocess.run(['cargo', 'build', '--quiet', '--release', '--lib'], cwd=sample,
                           check=True, env=dict(os.environ, RELOAD_VARIANT=variant))
            image = target.parent / 'release' / ('libnative_module' + suffix)
        digest = sha256(image.read_bytes()).hexdigest()
        directory = root / digest
        directory.mkdir(mode=0o700)
        shutil.copyfile(image, directory / ('rules' + suffix)).chmod(0o500)
        receipt = dict(sha256=digest, abi=1, version=variant, platform=platform)
        (directory / 'receipt.json').write_text(json.dumps(receipt))
        result[variant] = digest
    return result


def status(host):
    return json.loads(host.request(route(host)))


def request(host, artifact, **overrides):
    state = status(host)
    fields = {key: state[key] for key in ('protocol', 'shard', 'session', 'generation', 'patch_revision')}
    fields.update(request_id=uuid.uuid4().hex, kind='whole', artifact=artifact, source=artifact)
    fields.update(overrides)
    return fields


def send(host, req):
    reply = json.loads(host.request(route(host), json.dumps(req).encode(), 'POST'))
    assert reply['generation'] == req['generation'] + 1 and reply['artifact'] == req['artifact']
    return reply


def switch(host, artifact):
    return send(host, request(host, artifact))


def refusals(host, builds):
    before = status(host)
    token = host.token
    host.token = None
    refused(lambda: status(host), 'HTTP 403')
    host.token = token
    refused(lambda: switch(host, '../rules.so'), 'digest')
    refused(lambda: send(host, request(host, builds['second'], path='rules.so')), 'unknown field')
    directory = host.data.parent / builds['second']
    directory.chmod(0o755)
    try:
        refused(lambda: switch(host, builds['second']), 'private rules directory')
    finally:
        directory.chmod(0o700)
    for changes in [dict(session='stale'), dict(shard='other'), dict(protocol=2), dict(patch_revision=1)]:
        refused(lambda: send(host, request(host, builds['second'], **changes)))
    for variant, reason in [('abi', 'ABI'), ('layout', 'native_shard_stop'), ('panic', 'open panicked')]:
        refused(lambda: switch(host, builds[variant]), reason)
        assert status(host) == before
        host.call('put', [3])
        host.call('verify', [30])


def fields(raw):
    row = json.loads(raw)
    return list(row.values()) if isinstance(row, dict) else row


def update(stream):
    while True:
        [(kind, body)] = json.loads(read_text(stream)).items()
        if kind != 'IdentityToken':
            break
    message = {'InitialSubscription': 'database_update', 'TransactionUpdateLight': 'update'}
    tables = body[message[kind]]['tables']
    return {table['table_name']: [[fields(row) for change in table['updates'] for row in change[side]]
                                 for side in ('deletes', 'inserts')] for table in tables}


def calls(host, stream, stop, observed):
    value = 7
    n = 0
    while not stop.is_set():
        n += 1
        host.call('put', [n])
        [[actual]] = host.rows('SELECT value FROM volatile_live WHERE id = 7')
        assert actual in (10 * n, 10 * n + 1), (actual, n)
        assert host.rows('SELECT value FROM saved WHERE id = 7') == [[actual]]
        changes = update(stream)
        assert changes == {'volatile_live': [[[7, value]], [[7, actual]]],
                           'volatile_notice': [[], [[actual]]]}, (changes, n)
        value = actual
        observed.append(value)
        time.sleep(0.02)


def under_load(host, root, builds):
    host.call('many')
    observed, pauses = [], []
    with subscribe(host, ['SELECT * FROM volatile_live WHERE id = 7', 'SELECT * FROM volatile_notice']) as stream:
        assert update(stream)['volatile_live'] == [[], [[7, 7]]]
        stop = threading.Event()
        with ThreadPoolExecutor(max_workers=2) as pool:
            running = pool.submit(calls, host, stream, stop, observed)
            try:
                req = request(host, builds['slow'])
                installing = pool.submit(send, host, req)
                host.wait_until(lambda: (root / 'preparing').exists() or installing.done(), 'missing publish check')
                host.call('arm')
                count = len(observed)
                receipt = installing.result()
                assert receipt['columns_changed'] and len(observed) > count, 'old rules stopped during preparation'
                assert send(host, req) == receipt
                assert json.loads(host.request(route(host) + '?request_id=' + req['request_id'])) == receipt
                refused(lambda: send(host, dict(req, request_id='stale')), 'stale generation')
                host.call('added_call')
                assert not host.rows('SELECT * FROM volatile_added')
                host.sql('INSERT INTO volatile_added (n) VALUES (6)')
                host.sql('INSERT INTO added (n) VALUES (5)')
                host.wait_until(lambda: not host.rows('SELECT id FROM volatile_alarm'), 'first timer did not fire')
                assert host.rows('SELECT * FROM ordinary') == [[1, 1]], 'missed or duplicate timer'
                for i in range(20):
                    host.call('arm')
                    result = switch(host, builds['slow' if i % 2 else 'second'])
                    pauses.append(result['pause_us'] / 1000)
                    assert not result['columns_changed']
                    start = len(observed)
                    host.wait_until(lambda: len(observed) > start + 1 and observed[-1] % 10 == 1 - i % 2,
                                    'rule did not switch')
                    host.wait_until(lambda: not host.rows('SELECT id FROM volatile_alarm'), 'timer did not fire')
                    # Changed columns drop the reserved ids of a live table, so ids may skip.
                    fired = [timer for _, timer in sorted(host.rows('SELECT * FROM ordinary'))]
                    assert len(fired) == i + 2 and fired == sorted(set(fired)), ('missed or duplicate timer', fired)
            finally:
                stop.set()
                running.result()
    assert len(pauses) == 20
    mappings = Path('/proc') / (root / 'pid').read_text() / 'smaps'
    if mappings.exists() and os.access(mappings, os.R_OK):
        resident, path = {}, None
        for line in mappings.read_text().splitlines():
            if '-' in line.split()[0]:
                path = line.split()[5] if str(root) in line and line.endswith(' (deleted)') else None
            elif line.startswith('Rss:') and path:
                resident[path] = resident.get(path, 0) + int(line.split()[1])
        if resident:
            print(f'{len(resident)} retained images, median {median(resident.values())} KiB resident, '
                  f'{(root / builds["second"] / "rules.so").stat().st_size // 1024} KiB file')
    print(f'{len(observed)} calls and deltas, 21 timers, 50000 rows. Writer pause in ms '
          f'median {median(pauses):.3f}, worst {max(pauses):.3f}', flush=True)
    rows = sorted(host.rows('SELECT * FROM volatile_live'))
    assert rows == [[i, observed[-1] if i == 7 else i] for i in range(1, 50_001)]
    metrics = parse_metrics(host.request('/v1/metrics').decode())
    assert any(value == 50_000 for (name, labels), value in metrics.items()
               if name == 'spacetime_num_table_rows' and dict(labels).get('table_name') == 'volatile_live')
    before = status(host)
    refused(lambda: switch(host, builds['lost']), 'live rows changed')
    with subscribe(host, ['SELECT * FROM volatile_added']) as active:
        assert update(active)['volatile_added'] == [[], [[6]]]
        refused(lambda: switch(host, builds['append']), 'subscription uses the old layout of volatile_added')
    assert status(host) == before
    assert host.rows('SELECT * FROM added') == [[5]]
    assert host.rows('SELECT * FROM volatile_added') == [[6]]
    host.call('verify', [observed[-1]])
    return observed[-1]


def kill(host, marker):
    pid = host.wait_until(lambda: marker.exists() and marker.read_text(), 'missing kill point')
    restarts = host.log_text().count('restart in ')
    os.kill(int(pid), signal.SIGKILL)
    host.wait_until(lambda: host.log_text().count('restart in ') > restarts, 'Host survived SIGKILL')
    host.stop()
    host.start()


def recovery(host, root, builds, last):
    old = status(host)
    with ThreadPoolExecutor(max_workers=1) as pool:
        pending = pool.submit(switch, host, builds['kill'])
        kill(host, root / 'paused')
        try:
            pending.result()
        except (OSError, RuntimeError):
            pass
        else:
            raise AssertionError('interrupted reload succeeded')
    assert status(host)['session'] != old['session'] and status(host)['program'] == old['program']
    assert host.rows('SELECT * FROM added') == [[5]]
    assert host.rows('SELECT value FROM saved') == [[last]]
    assert not host.rows('SELECT * FROM volatile_live')
    host.call('put', [4])
    host.call('verify', [40])
    host.sql('INSERT INTO volatile_added (n) VALUES (9)')
    with subscribe(host, ['SELECT * FROM volatile_live WHERE id = 7']) as stream:
        assert update(stream)['volatile_live'] == [[], [[7, 40]]]
        receipt = switch(host, builds['append'])
        assert receipt['columns_changed']
        assert host.rows('SELECT * FROM volatile_added') == [[9, 17]]
        assert host.rows('SELECT * FROM added') == [[5, 17]]
        host.call('verify', [40])
        host.call('put', [5])
        assert update(stream)['volatile_live'] == [[[7, 40]], [[7, 51]]]
    kill(host, root / 'pid')
    assert status(host)['program'] == receipt['program']
    assert host.rows('SELECT value FROM saved') == [[51]]
    assert host.rows('SELECT * FROM added') == [[5, 17]]
    assert not host.rows('SELECT * FROM volatile_added')
    host.call('put', [4])
    host.call('verify', [41])


if __name__ == '__main__':
    target = Path(os.environ['CARGO_TARGET_DIR']).resolve() / 'debug'
    with tempfile.TemporaryDirectory(dir=target.parent) as tmp:
        root = Path(tmp)
        builds = images(Path(sys.argv[1]).resolve(), target, root)
        host = Shard(target / 'spacetimedb-standalone', root)
        try:
            os.environ.pop('LYRACORE_NATIVE_DEV', None)
            host.start()
            host.install(builds['first'])
            refused(lambda: status(host), 'HTTP 404')
            host.stop()
            os.environ['LYRACORE_NATIVE_DEV'] = '1'
            host.start()
            refusals(host, builds)
            last = under_load(host, root, builds)
            recovery(host, root, builds, last)
            host.database = 'generated'
            host.install(builds['handles'], host.database)
            host.call('before_reload')
            forgot = host.log_text().count('the rules forget')
            refused(lambda: switch(host, builds['fewer']), 'cannot remove tables, only a publish can: more')
            switch(host, builds['handles'])
            assert host.log_text().count('the rules forget') == forgot + 1, 'the old rules keep their memory'
            host.call('after_reload')
            print('native whole reload passed')
        except BaseException:
            print(host.log_text()[-3500:], file=sys.stderr)
            raise
        finally:
            host.stop()
            host.log.close()
