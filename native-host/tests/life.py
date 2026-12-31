"""Run the native Shard lifecycle against the standalone Host with the bindings sample."""
from contextlib import contextmanager, suppress
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import threading
import time

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
from host import Host, free_port

SUFFIX = '.dylib' if sys.platform == 'darwin' else '.so'


def stage(image, root, version):
    """Installs a library under the rules directory `root` and returns its digest."""
    platform = next(line.split()[1] for line in subprocess.check_output(
        ['rustc', '-vV'], text=True).splitlines() if line.startswith('host:'))
    digest = hashlib.sha256(image.read_bytes()).hexdigest()
    directory = root / digest
    directory.mkdir(mode=0o700)
    shutil.copyfile(image, directory / ('rules' + SUFFIX)).chmod(0o500)
    receipt = dict(sha256=digest, abi=1, version=version, platform=platform)
    (directory / 'receipt.json').write_text(json.dumps(receipt))
    return digest


def modules(bindings, target, root):
    sample = root / 'native-module'
    shutil.copytree(bindings / 'tests/native-module', sample, ignore=shutil.ignore_patterns('target'))
    subprocess.run(['git', 'apply', HERE / 'life.patch'], cwd=sample, check=True,
                   env=dict(os.environ, GIT_CEILING_DIRECTORIES=str(root)))
    manifest = sample / 'Cargo.toml'
    manifest.write_text(manifest.read_text().replace('path = "../.."', f'path = "{bindings}"')
                        + '\n[[example]]\nname = "package"\ncrate-type = ["cdylib"]\n\n[features]\npackage = []\n')
    shutil.copyfile(HERE / 'package.rs', sample / 'examples/package.rs')
    for variant in ['first', 'broken', 'second', 'volatile', 'event', 'rename', 'write', 'live', 'append',
                    'broken append', 'package', 'no package']:
        build = ['--example', 'package'] if 'package' in variant else ['--lib']
        if variant == 'package':
            build += ['--features', 'package']
        subprocess.run(['cargo', 'build', *build, '--quiet'], cwd=sample, check=True,
                       env=dict(os.environ, LIFE_VARIANT=variant))
        image = target / (('examples/libpackage' if 'package' in variant else 'libnative_module') + SUFFIX)
        yield variant, stage(image, root, variant)


def refused(call, reason=''):
    try:
        call()
    except RuntimeError as error:
        assert reason in str(error), error
        return str(error)
    else:
        raise AssertionError(f'expected a refusal containing {reason!r}')


class Shard(Host):
    def __init__(self, binary, root):
        super().__init__(binary)
        self.database = 'life'
        self.data = root / 'data'
        self.data.mkdir()
        self.private, self.public = root / 'private.pem', root / 'public.pem'
        subprocess.run(['openssl', 'genpkey', '-algorithm', 'EC', '-pkeyopt', 'ec_paramgen_curve:P-256',
                        '-out', self.private], check=True)
        subprocess.run(['openssl', 'pkey', '-in', self.private, '-pubout', '-out', self.public], check=True)
        self.operator_token = root / 'token'
        self.http_port = free_port()
        self.log_path = root / 'host.log'
        self.log = self.log_path.open('w')
        self.env = dict(LYRACORE_RULES_DIR=str(root), LYRACORE_WATCHDOG_SECONDS='2')

    def start(self):
        self.process = subprocess.Popen([
            self.binary, 'start', '--listen-addr', f'127.0.0.1:{self.http_port}', '--non-interactive',
            '--jwt-priv-key-path', self.private, '--jwt-pub-key-path', self.public,
            '--data-dir', self.data, '--page_pool_max_size', '268435456'],
            env=dict(os.environ, LYRACORE_NATIVE_OPERATOR_TOKEN=str(self.operator_token), **self.env),
            stdout=self.log, stderr=subprocess.STDOUT)
        self.wait_until(lambda: self.process.poll() is not None or self.identify(), 'Host not ready', timeout=15)
        assert self.process.poll() is None, self.log_text()[-500:]

    def plan(self, digest, database=None):
        result = self.request(f'/v1/database/{database or self.database}/pre_publish?host_type=Native&style=NoColor',
                              digest.encode(), 'POST', 'application/octet-stream')
        plan = json.loads(result)
        if 'ManualMigrate' in plan:
            raise RuntimeError(plan['ManualMigrate']['reason'])
        return plan['AutoMigrate']

    def install(self, digest, database=None, token=None):
        query = f'&policy=BreakClients&token={token}' if token else ''
        return self.request(f'/v1/database/{database or self.database}?host_type=Native{query}',
                            digest.encode(), 'PUT', 'application/octet-stream', timeout=25)

    def history(self, database=None):
        return [x for _, x, _ in sorted(self.rows('SELECT * FROM history', database))]

    def await_action(self, action, count=1):
        def committed():
            try:
                return self.history().count(action) >= count
            except (RuntimeError, OSError):
                return False
        self.wait_until(committed, f'missing action {action}', timeout=12)


@contextmanager
def blocked(host, reducer):
    """The call `reducer` keeps the thread of the rules. It can end with the Host."""
    def call():
        with suppress(RuntimeError, OSError):
            host.call(reducer)
    thread = threading.Thread(target=call)
    thread.start()
    time.sleep(0.2)
    assert thread.is_alive(), f'{reducer} did not block'
    yield
    thread.join()


def timers(host, saved):
    def schedule(key, delay, interval=False, abort=False):
        host.call('schedule', [saved, key, delay, interval, abort])

    def cancel(abort=False):
        host.call('cancel', [saved, abort])

    def empty():
        if saved:
            assert not host.rows('SELECT id FROM saved_alarm')
        else:
            host.call('empty')

    # A slow machine can only make an action later, so these checks look for one that came too early.
    offset = 1 if saved else 0
    start = time.monotonic()
    schedule(20, 1_000_000)
    refused(lambda: schedule(20, 1, abort=True))
    refused(lambda: cancel(True))
    host.await_action(20, offset + 1)
    assert time.monotonic() - start > 0.5, host.history()
    schedule(30, 1_000_000)
    start = time.monotonic()
    schedule(30, 2_000_000)
    host.await_action(30, offset + 1)
    assert time.monotonic() - start > 1.5, host.history()
    schedule(40, 1_000_000)
    cancel()
    schedule(50, -1)
    time.sleep(1.1)
    empty()
    assert not set(host.history()).intersection([40, 50]), host.history()
    previous = host.history().count(51)
    schedule(51, 100_000, True)
    host.await_action(51, previous + 2)
    cancel()
    count = host.history().count(51)
    time.sleep(0.25)
    assert host.history().count(51) == count
    schedule(60, 40_000, True)
    host.await_action(60, 2 * (offset + 1))
    time.sleep(0.1)
    assert host.history().count(60) == 2 * (offset + 1)
    empty()


def lifecycle(host, images):
    first, second = images['first'], images['second']
    refused(lambda: host.install('../bad'))
    refused(lambda: host.install('0' * 64))
    wrong = host.data.parent / ('1' * 64)
    shutil.copytree(host.data.parent / first, wrong)
    receipt = wrong / 'receipt.json'
    receipt.write_text(json.dumps(dict(json.loads(receipt.read_text()), sha256=wrong.name)))
    refused(lambda: host.install(wrong.name), 'digest mismatch')
    receipt.write_text(json.dumps(dict(json.loads(receipt.read_text()), platform='wrong')))
    refused(lambda: host.install(wrong.name), 'wrong native platform')
    refused(lambda: host.install(images['broken'], 'invalid'), 'broken start')
    refused(lambda: host.install(images['live'], 'invalidlive'), 'native_shard_publish')
    host.install(first)
    assert host.rows('SELECT program_kind FROM st_module') == [[2]]
    host.await_action(10)
    assert host.history() == [1, 2, 10], host.history()
    timers(host, False)
    timers(host, True)
    host.call('put', [42])
    host.call('schedule', [True, 70, 1_000_000, False, False])
    host.stop()
    assert host.process.returncode == 0 and not (host.data / 'unsaved').exists()
    host.start()
    host.await_action(70)
    assert host.history()[-4:] == [3, 2, 10, 70], host.history()
    host.call('empty')
    host.install(first, 'other')
    host.call('put', [666], 'other')
    host.stop()
    host.start()
    host.await_action(10, 3)
    refused(lambda: host.call('empty', database='other'))
    host.install(second, 'other')
    assert host.rows('SELECT value FROM saved', 'other') == [[666]]
    refused(lambda: host.install(images['broken'], 'other'), 'broken start')
    refused(lambda: host.call('empty', database='other'))
    host.install(second, 'other')
    assert host.rows('SELECT value FROM saved', 'other') == [[666]]
    refused(lambda: host.install(images['write']))
    refused(lambda: host.install(images['live']), 'native_shard_publish')
    host.install(second)
    assert not host.rows('SELECT * FROM added')
    host.sql('INSERT INTO added (n) VALUES (5)')
    for variant in ['rename', 'volatile', 'event', 'first']:
        refused(lambda: host.plan(images[variant]))
        refused(lambda: host.install(images[variant]))
    assert host.rows('SELECT value FROM saved') == [[42]]
    assert host.history().count(1) == 1 and 9 not in host.history()
    host.stop()
    directory = host.data.parent / second
    receipt = directory / 'receipt.json'
    original = receipt.read_text()
    receipt.write_text(json.dumps(dict(json.loads(original), version='wrong')))
    host.start()
    refused(lambda: host.call('empty'))
    receipt.write_text(original)
    host.install(second)
    assert host.rows('SELECT value FROM saved') == [[42]]
    host.install(second, 'other')
    plan = host.plan(images['append'])
    assert plan['break_clients'], plan
    refused(lambda: host.install(images['append']))
    host.install(images['append'], token=plan['token'])
    assert host.rows('SELECT * FROM added') == [[5, 17]]
    # A restored backup can name rules that nobody has any more. Its Shard waits for a publish.
    host.stop()
    gone = directory.rename(directory.with_name('gone'))
    host.start()
    assert host.rows('SELECT * FROM added') == [[5, 17]]
    refused(lambda: host.call('empty', database='other'))
    host.install(images['append'], 'other', host.plan(images['append'], 'other')['token'])
    assert host.rows('SELECT value FROM saved', 'other') == [[666]]
    gone.rename(directory)


def removed_tables(host, images):
    """A publish removes the empty tables of a Package. The same library brings them back empty."""
    package, without = images['package'], images['no package']
    full = 'do not declare them: package_note (1), package_row (1)'

    def play(value):
        host.call('check', [0, 0])
        host.call('put', [value])
        host.call('check', [value, value])
        host.call('check', [value, value])
        return host.rows('SELECT writes FROM heard')

    host.database = 'package'
    host.install(package)
    [[writes]] = play(5)
    assert writes
    refused(lambda: host.plan(without), full)
    host.call('clear')
    plan = host.plan(without)
    for table in ['package_note', 'package_row', 'volatile_package_unit']:
        assert f'Removed table: {table}' in plan['migrate_plan'], plan
    # Rows that come after the plan stop the publish too, and the old rules go on.
    host.call('put', [6])
    refused(lambda: host.install(without, token=plan['token']), full)
    host.call('check', [6, 6])
    host.call('clear')
    host.install(without, token=plan['token'])
    refused(lambda: host.rows('SELECT * FROM package_row'))
    refused(lambda: host.call('check', [0, 0]))
    # The Host still has this library loaded. Nothing of its first tables may come back.
    host.install(package)
    assert play(7) == [[writes]]
    host.stop()
    host.start()
    host.call('check', [7, 0])
    host.call('clear')
    host.install(without, token=host.plan(without)['token'])
    # These rules save nothing at a stop, so it does not wait for their call.
    with blocked(host, 'block'):
        host.stop()
    assert host.process.returncode == 0 and not (host.data / 'unsaved').exists()
    host.start()
    assert host.rows('SELECT id FROM heard') == [[1]]
    host.install(package)
    assert play(8) == [[writes]]
    host.database = 'life'


def publish_saves(host, images):
    """The old rules save what only they hold as their last work. The new rules start from the saved rows."""
    root = host.data.parent
    first, second = images['first'], images['second']
    # The loader reads nothing behind the last section, so these are the same rules with another digest.
    copy = root / 'copy'
    copy.write_bytes((root / second / ('rules' + SUFFIX)).read_bytes() + b'again')
    again = stage(copy, root, 'again')

    def play(value):
        """Changes a value that lives in memory, while a timer that lives there too is due every 2 ms."""
        host.call('play', [value])
        host.call('schedule', [False, 20, 2_000, True, False])
        goes_on()

    def goes_on():
        host.await_action(20, host.history().count(20) + 2)

    def saved():
        return host.rows('SELECT value FROM saved')

    host.database = 'publish'
    host.install(first)
    host.call('put', [1])
    play(2)
    host.install(second)
    host.await_action(10, 2)
    # No firing between the save and the start.
    assert saved() == [[2]] and host.history()[-3:] == [3, 2, 10], (saved(), host.history()[-5:])

    # This migration refuses after the save, and the old rules go on with all that they hold.
    token = host.plan(first)['token']
    host.sql('INSERT INTO added (n) VALUES (5)')
    play(3)
    refused(lambda: host.install(first, token=token), 'do not declare them: added (1)')
    goes_on()
    host.call('verify', [3])
    assert host.history().count(3) == 2 and host.history().count(2) == 2

    # The publish asks for the save while a slow timer runs and another one waits. The save has the latest time.
    host.call('schedule', [True, 53, 50_000, False, False])
    host.call('schedule', [False, 54, 100_000, False, False])
    with blocked(host, 'busy'):
        refused(lambda: host.install(first, token=token), 'do not declare them: added (1)')
    history = sorted(host.rows('SELECT * FROM history'))[-3:]
    times = [at for _, _, at in history]
    assert [action for _, action, _ in history] == [53, 54, 3] and times == sorted(times), history

    play(999)
    refused(lambda: host.install(again), 'the running rules could not save, so they were not replaced: broken stop')
    goes_on()
    assert host.rows('SELECT value FROM volatile_live') == [[999]] and saved() == [[3]]
    assert host.history().count(2) == 2

    # Rules that panic hold nothing more, so the new ones start from the last save.
    play(998)
    host.install(again)
    host.await_action(10, 3)
    assert saved() == [[3]] and host.history()[-2:] == [2, 10] and host.history().count(2) == 3
    assert 'did not save, so its Characters return to their last save' in host.log_text()

    play(4)
    broken = images['broken append']
    refused(lambda: host.install(broken, token=host.plan(broken)['token']), 'broken start')
    refused(lambda: host.rows('SELECT * FROM volatile_live'), 'no such module')
    # The migration added a column, so the rules from before no longer fit.
    refused(lambda: host.install(second), 'Removing a column other from table added')
    host.install(images['append'])
    assert saved() == [[4]]

    # A save that hangs ends as every call that hangs does.
    play(997)
    try:
        host.install(again)
    except (RuntimeError, OSError):
        pass
    else:
        raise AssertionError('a stuck save returned')
    host.await_action(10, 5)
    assert saved() == [[4]] and 'blocked in native_shard_stop' in host.log_text()
    host.database = 'life'


def faults(host):
    for reducer, value in [('panic', 42), ('bad_finish', 89)]:
        starts = host.history().count(2)
        try:
            host.call(reducer)
        except RuntimeError:
            pass
        host.await_action(10, starts + 1)
        assert host.history().count(2) == starts + 1
        assert 'restart in ' not in host.log_text()
        assert host.rows('SELECT value FROM saved') == [[value]]
        host.call('empty')

    starts = host.history().count(2)
    host.call('schedule', [True, 52, 200_000, False, False])
    host.await_action(10, starts + 1)
    assert not host.rows('SELECT id FROM saved_alarm')
    assert 52 not in host.history()
    assert 'restart in ' not in host.log_text()

    for i in range(2):
        starts = host.history().count(2)
        try:
            host.call('block')
        except (RuntimeError, OSError):
            pass
        else:
            raise AssertionError('a stuck call returned')
        host.await_action(10, starts + 1)
        # A 4 would be a disconnect of the last run that came before the start.
        assert host.history()[-2:] == [2, 10] and 4 not in host.history(), host.history()
        assert host.rows('SELECT value FROM saved') == [[89]]
        assert f'restart in {1 << i}s' in host.log_text() and 'blocked in block' in host.log_text()


if __name__ == '__main__':
    target = Path(os.environ['CARGO_TARGET_DIR']).resolve() / 'debug'
    with tempfile.TemporaryDirectory(dir=target.parent) as tmp:
        root = Path(tmp)
        images = dict(modules(Path(sys.argv[1]).resolve(), target, root))
        host = Shard(target / 'spacetimedb-standalone', root)
        try:
            host.start()
            lifecycle(host, images)
            removed_tables(host, images)
            faults(host)
            publish_saves(host, images)
            host.call('put', [999], 'other')
            host.stop()
            assert host.process.returncode != 0 and (host.data / 'unsaved').is_file()
            print('native Shard lifecycle passed')
        except BaseException:
            print(host.log_text()[-5000:], file=sys.stderr)
            raise
        finally:
            host.stop()
            host.log.close()
