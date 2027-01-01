"""Gives new native rules to a Realm that runs a WASM Module, and to one whose native rules fail every save.
Refuses what does not fit and survives kills."""
from collections import Counter
import fcntl
import json
import os
from pathlib import Path
import random
import re
import resource
import shutil
import socket
import struct
import subprocess
import sys
import tempfile
import termios
import time

from life import HERE, SUFFIX, Shard, free_port, refused, stage

# Each Shard with the values that the old rules saved in it.
SHARDS = {'north': [1, 2, 3], 'south': [4, 5, 6, 7, 8]}
KILLS, CUTS = 30, 12
REFUSED = 78


def images(bindings, target, root):
    """The two WASM Modules, and the digests of the native libraries."""
    sample = root / 'sample'
    shutil.copytree(bindings / 'tests/native-module', sample, ignore=shutil.ignore_patterns('target'))
    features = ['old', 'foreign', 'fewer', 'changed', 'picky']
    manifest = sample / 'Cargo.toml'
    manifest.write_text(manifest.read_text().replace('path = "../.."', f'path = "{bindings}"')
                        + '\n[features]\n' + ''.join(f'{name} = []\n' for name in features)
                        + 'stuck = ["old"]\n')
    shutil.copyfile(HERE / 'convert.rs', sample / 'src/lib.rs')
    build = ['cargo', 'build', '--lib', '--quiet', '--features']
    for name in ['old', 'foreign']:
        subprocess.run([*build, name, '--release', '--target', 'wasm32-unknown-unknown'], cwd=sample, check=True)
        yield name, (target / 'wasm32-unknown-unknown/release/native_module.wasm').read_bytes()
    for name in ['new', 'fewer', 'changed', 'picky', 'stuck']:
        subprocess.run([*build, '' if name == 'new' else name], cwd=sample, check=True)
        yield name, stage(target / 'debug' / ('libnative_module' + SUFFIX), root, name)


class Realm(Shard):
    def __init__(self, binary, root, images):
        super().__init__(binary, root)
        self.images = images
        self.saved = root / 'saved'
        self.interrupted = root.parent / 'interrupted-control-db'
        shutil.rmtree(self.interrupted, ignore_errors=True)
        self.native_env = self.env

    def begin(self, old, status):
        """Makes the Realm that the checks start from. With the rules `old` its Host ends with `status`."""
        wasm = isinstance(self.images[old], bytes)
        publish = self.publish if wasm else self.install
        self.old_env, self.old_status = {} if wasm else self.native_env, status
        for directory in [self.data, self.saved]:
            shutil.rmtree(directory, ignore_errors=True)
        self.data.mkdir()
        self.env = self.old_env
        self.start()
        for name, values in SHARDS.items():
            publish(self.images[old], name)
            for value in values:
                self.call('put', [value], name)
        self.stop()
        shutil.copytree(self.data, self.saved)

    def publish(self, module, database):
        """Publishes a WASM Module."""
        self.request(f'/v1/database/{database}?host_type=Wasm', module, 'PUT', 'application/wasm')

    def restore(self, saved=None):
        shutil.rmtree(self.data)
        shutil.copytree(saved or self.saved, self.data)

    def files(self):
        """The files of the Shards. Every start rewrites those of the control database."""
        return {path.relative_to(self.data): path.read_bytes()
                for path in (self.data / 'replicas').rglob('*') if path.is_file()}

    def record(self):
        """The Realm Record, or `None` before the Realm has one."""
        path = self.data / 'realm.json'
        return json.loads(path.read_text()) if path.exists() else None

    def logs(self):
        return {path: content for path, content in self.files().items()
                if path.suffix == '.log' and 'clog' in path.parts}

    def command(self, *options, rules='new'):
        rules = self.images.get(rules, rules)
        return dict(args=[self.binary, 'convert', '--data-dir', self.data, '--rules', rules, *options],
                    env=dict(os.environ, **self.native_env), stdout=subprocess.PIPE, text=True)

    def convert(self, *options, **rules):
        done = subprocess.run(**self.command(*options, **rules), stderr=subprocess.PIPE, timeout=60)
        if done.returncode:
            raise RuntimeError(done.stderr)
        return done.stdout + done.stderr

    def require(self, new):
        """Both Shards serve all their rows with the old rules, or with the new ones."""
        self.env = self.native_env if new else self.old_env
        self.start()
        for name, values in SHARDS.items():
            assert self.rows('SELECT program_kind FROM st_module', name) == [[2 if self.env else 0]]
            assert sorted(self.rows('SELECT * FROM saved', name)) == [[*row] for row in enumerate(values, 1)]
            # The new rules append a column, and 7 is its default.
            notes = [[id, 7] if new else [id] for id, _ in enumerate(values, 1)]
            assert sorted(self.rows('SELECT * FROM note', name)) == notes
            assert not self.rows('SELECT * FROM volatile_unit', name)
            self.call('put', [9], name)
            if new:
                assert self.rows('SELECT * FROM added', name) == [[len(values) + 1]]
                refused(lambda: self.rows('SELECT * FROM retired', name))
            else:
                assert not self.rows('SELECT * FROM retired', name)
        self.stop()
        assert self.process.returncode == (0 if new else self.old_status), self.log_text()[-2000:]


def refuses(realm, call, *reasons):
    before = realm.files()
    for reason in reasons:
        error = refused(call, reason)
    assert realm.files() == before, reasons
    return error


def refusals(realm):
    for options in [['--check'], []]:
        refuses(realm, lambda: realm.convert(*options, rules='0' * 64), 'missing')
        refuses(realm, lambda: realm.convert(*options, rules='picky'), 'Nothing was changed',
                'not for ["volatile_unit"]')
        refuses(realm, lambda: realm.convert(*options, rules='changed'), 'north: ', 'south: ',
                'column value in table saved', 'Nothing was changed.')
        refuses(realm, lambda: realm.convert(*options, rules='fewer'),
                'north: these tables have rows, and the new rules do not declare them: note (3)',
                'south: these tables have rows, and the new rules do not declare them: note (5)',
                'Nothing was changed.')
    before = realm.files()
    said = realm.convert('--check')
    assert all(f'{name}: takes the new rules\n' in said for name in SHARDS), said
    assert realm.files() == before
    realm.require(new=False)


def unconverted(realm):
    """No Host starts a Realm with a WASM Module, and `convert` takes only the Shards of a stopped one."""
    realm.restore()
    realm.env = realm.native_env
    refuses(realm, lambda: started(realm), 'must be converted first')
    assert realm.process.returncode == REFUSED and 'restart in' not in realm.log_text()
    realm.require(new=False)

    realm.restore()
    realm.start()
    refused(realm.convert, f'owned by pid Some({realm.process.pid})')
    assert realm.rows('SELECT value FROM saved', 'north')
    realm.publish(realm.images['foreign'], 'foreign')
    # A read waits until the publish is on disk. The stop does not, because this Shard has no Shard Stop.
    assert realm.rows('SELECT program_kind FROM st_module', 'foreign') == [[0]]
    realm.stop()
    for options in [['--check'], []]:
        refuses(realm, lambda: realm.convert(*options), 'foreign: it is not a Shard of LyraCore\nNothing was changed.')


def players(realm):
    """The game ports close every connection while the Shard has old rules, and the log says why once."""
    realm.restore()
    ports = dict(WORLD=free_port(), LOGON=free_port())
    realm.env = dict(LYRACORE_NATIVE_DATABASE='north',
                     **{f'LYRACORE_NATIVE_{name}_ADDR': f'127.0.0.1:{port}' for name, port in ports.items()})
    realm.start()
    for port in [*ports.values()] * 2:
        with socket.create_connection(('127.0.0.1', port), timeout=15) as player:
            assert player.recv(1) == b'', port
    realm.stop()
    assert realm.log_text().count('players need native rules') == 1, realm.log_text()[-2000:]


def started(realm):
    try:
        realm.start()
    except AssertionError as error:
        raise RuntimeError(error) from error


def conversion(realm):
    realm.restore()
    assert realm.convert().count(': has the new rules') == 2
    done = realm.files()
    assert realm.convert('--check').count('already has the new rules') == 2
    assert realm.convert().count(': has the new rules') == 2
    assert realm.files() == done
    realm.require(new=True)


def realm_record(realm):
    """The record keeps the creator. A Host and its `convert` refuse the data of a later Release and change no file."""
    def everything():
        return {path: path.is_file() and path.read_bytes() for path in realm.data.rglob('*')}

    def same(reason):
        before = everything()
        for call in [realm.convert, lambda: realm.convert('--check'), lambda: started(realm)]:
            refused(call, reason)
            assert everything() == before, reason
        assert realm.process.returncode == REFUSED and 'restart in' not in realm.log_text()

    realm.restore()
    # The Host in this test is no part of a Release. Only native rules can have written a record before.
    created = 'source' if realm.old_env else '0.1'
    before = realm.record()
    assert before == (dict(format=1, created_by=created, updated_by='source') if realm.old_env else None)
    realm.convert('--check')
    assert realm.record() == before
    realm.convert()
    record = dict(format=1, created_by=created, updated_by='source')
    assert realm.record() == record
    path = realm.data / 'realm.json'
    later = dict(record, format=2, updated_by='0.3.0')
    path.write_text(json.dumps(later))
    realm.env = realm.native_env
    same('format 2, from LyraCore 0.3.0. This is a Source Checkout of LyraCore, which reads only up to format 1. '
         'Nothing was changed.')
    path.write_text('{')
    same('realm.json is damaged. Nothing was changed.')
    path.write_text(json.dumps(dict(record, updated_by='0.2.0')))
    realm.require(new=True)
    assert realm.record() == record


def recovered(realm):
    """How many Shards have the new rules after an interruption. The next run converts the others."""
    # CI uploads this copy if the recovery fails.
    shutil.copytree(realm.data / 'control-db', realm.interrupted)
    done = realm.convert('--check').count('already has the new rules')
    # An earlier Release must refuse also a Realm with only some new Shards.
    assert realm.record() or not done
    if not done:
        realm.require(new=False)
        realm.restore()
    realm.convert()
    realm.require(new=True)
    shutil.rmtree(realm.interrupted)
    return done


def kill_after(realm, said, line):
    """Kills the command when it has said this line of `said`. Its output is a pipe without room for the next line,
    so the command cannot go on before the kill."""
    reader, writer = os.pipe()
    size = fcntl.fcntl(writer, fcntl.F_SETPIPE_SZ, 4096)
    os.write(writer, bytes(size - said.index(line) - len(line)))
    process = subprocess.Popen(**dict(realm.command(), stdout=writer))
    realm.wait_until(lambda: int.from_bytes(fcntl.ioctl(reader, termios.FIONREAD, bytes(4)), sys.byteorder) == size,
                     f'the command did not say {line!r}', timeout=60)
    process.kill()
    process.wait()
    os.close(reader)
    os.close(writer)


def interruptions(realm):
    realm.restore()
    said = realm.convert()
    last = ['south: trying the new rules\n', 'north: has the new rules\n', 'south: has the new rules\n']
    for shards, line in enumerate(last):
        realm.restore()
        kill_after(realm, said, line)
        assert recovered(realm) == shards, line


def kills(realm):
    realm.restore()
    began = time.monotonic()
    realm.convert()
    seconds = time.monotonic() - began
    outcomes = Counter()
    for number in range(KILLS):
        realm.restore()
        process = subprocess.Popen(**realm.command())
        # Every third kill comes at any time, the others where a Shard or the control database is written.
        line = [None, ': saving\n', ': has the new rules\n'][number % 3]
        while line and not (heard := process.stdout.readline()).endswith(line):
            assert heard, process.wait()
        time.sleep(random.uniform(0, 0.1 if line else seconds))
        process.kill()
        process.communicate()
        outcomes[recovered(realm)] += 1
    print(f'{KILLS} kills by chance left this number of new Shards: {dict(outcomes)}')


def torn_writes(realm):
    """A power cut can leave any part of the last write, with or without zeros after it."""
    realm.restore()
    before = realm.logs()
    realm.convert()
    grown = [path for path, content in realm.logs().items() if content != before.get(path)]
    assert len(grown) == len(SHARDS), grown
    after = realm.logs()[grown[0]]
    old = before[grown[0]]
    assert after.startswith(old)
    # The first cuts are in the header of the write. It has 22 bytes.
    cuts = [0, 1, 8, 9, 20, 21] + [random.randrange(len(after) - len(old)) for _ in range(CUTS)]
    for number, cut in enumerate(cuts):
        kept = len(old) + cut
        torn = after[:kept] + bytes(len(after) - kept if number % 2 or cut < 22 else 0)
        saved = realm.saved / grown[0]
        saved.write_bytes(torn)
        realm.restore()
        assert recovered(realm) == 0, kept
        saved.write_bytes(old)
    # No Host opens a log without one whole write.
    for kept in [20, 100]:
        saved.write_bytes(old[:kept])
        realm.restore()
        refused(realm.convert, 'go back to your copy of the data directory')
    saved.write_bytes(old)


def new_log_file(realm, full):
    """Makes the Realm whose log of `north` has a new file with a few saves. The Host begins one after a save that has
    no end, or when the last file is full. Returns the last two files."""
    realm.restore()
    before = realm.logs()
    realm.env = realm.old_env
    realm.start()
    realm.call('put', [9], 'north')
    realm.stop()
    [last] = [path for path, content in realm.logs().items() if content != before[path]]
    realm.restore()
    if full:
        config = realm.data / 'config.toml'
        ordinary = config.read_text()
        config.write_text(ordinary.replace('# max-segment-size = 1073741824', 'max-segment-size = 65536'))
        assert config.read_text() != ordinary
    else:
        number = list(commits(before[last]))[-1][0] + 1
        (realm.data / last).write_bytes(before[last] + struct.pack('<QQHI', number, 0, 1, 1000) + b'cut')
    realm.start()
    for _ in range(3):
        realm.call('put', [9], 'north')
    realm.stop()
    [newest] = realm.logs().keys() - before.keys()
    # The Host takes a snapshot when a file is full. A cut in the first save of the next file stops that snapshot too.
    for snapshot in realm.data.glob('replicas/*/snapshots/*.snapshot_dir'):
        if snapshot.name >= newest.name:
            snapshot.with_suffix('.lock').touch()
    realm.saved = realm.saved.with_name('full' if full else 'torn')
    shutil.copytree(realm.data, realm.saved)
    return last, newest


def left_out(realm, newest, aside='.cut-1'):
    """The Shard opens without the file, with every earlier save, and keeps the file under another name."""
    realm.restore()
    files = realm.files()
    said = realm.convert('--check')
    assert f'north: the log file {newest.name} has only the start of its first save' in said, said
    assert realm.files() == files
    assert recovered(realm) == 0
    assert realm.files()[newest.with_suffix(aside)] == files[newest]
    realm.start()
    for name, values in SHARDS.items():
        assert sorted(realm.rows('SELECT value FROM saved', name)) == sorted([value] for value in values + [9])
    realm.stop()


def stays_closed(realm, reason):
    realm.restore()
    for options in [['--check'], []]:
        refuses(realm, lambda: realm.convert(*options), 'north: it does not open', reason)
    logs, said = realm.logs(), len(realm.log_text())
    realm.env = realm.old_env
    realm.start()
    refused(lambda: realm.rows('SELECT * FROM saved', 'north'))
    realm.stop()
    said = realm.log_text()[said:]
    assert reason in said and 'panicked' not in said, said[-2000:]
    assert realm.logs() == logs


def cut_first_saves(realm):
    """A crash can stop the first save into a new file of a log. The Shard stays closed if that save, or a later one,
    was perhaps complete."""
    plain = realm.saved
    for full in [False, True]:
        last, newest = new_log_file(realm, full)
        last, file = realm.saved / last, realm.saved / newest
        whole = file.read_bytes()
        end = list(commits(whole))[1][1]
        cut = whole[:34]
        if not full:
            for content in [whole[:18], whole[:10] + bytes(end - 10), cut + bytes(end - 34), whole[:end - 1]]:
                file.write_bytes(content)
                left_out(realm, newest)
        file.write_bytes(cut)
        left_out(realm, newest)

        for reason, content in {'a complete save follows it': cut + bytes(end - 34) + whole[end:],
                                'its end is in the file': whole[:end - 1] + bytes([whole[end - 1] ^ 1]),
                                'only its length is wrong': whole[:30] + b'\1' + whole[31:end] + bytes(5000)}.items():
            file.write_bytes(content)
            stays_closed(realm, reason)
        file.write_bytes(cut)
        content = last.read_bytes()
        last.unlink()
        stays_closed(realm, 'it is the only file')
        last.write_bytes(content)

        # A second power cut can stop the Host at each step when it sets the file aside.
        index, aside = file.with_suffix('.ofs'), file.with_suffix('.cut-1')
        index.unlink()
        left_out(realm, newest)
        file.rename(aside)
        realm.restore()
        assert recovered(realm) == 0
        file.write_bytes(whole[:10])
        realm.restore()
        assert recovered(realm) == 0
        file.write_bytes(cut)
        left_out(realm, newest, '.cut-2')

        snapshots = file.parent.parent / 'snapshots'
        newer = snapshots / file.name.replace('.stdb.log', '.snapshot_dir')
        shutil.rmtree(newer, ignore_errors=True)
        newer.with_suffix('.lock').unlink(missing_ok=True)
        next(snapshots.glob('*01.snapshot_dir')).rename(newer)
        next(newer.glob('*.snapshot_bsatn')).rename(newer / f'{newer.stem}.snapshot_bsatn')
        stays_closed(realm, 'a snapshot is newer than it')
        realm.saved = plain


def unfinished_snapshots(realm):
    """A kill or a power cut can leave a snapshot of the control database empty, half written or full of zeros."""
    # The first start of a Realm writes no snapshot, so the unfinished one can be the only one.
    realm.restore()
    realm.convert('--check')
    opened = realm.saved.with_name('opened')
    shutil.copytree(realm.data, opened)
    assert not list((realm.saved / 'control-db').glob('snap.*'))
    [last] = (opened / 'control-db').glob('snap.*')
    whole = last.read_bytes()
    name = f'snap.{int(last.suffix[1:], 16) + 1:016X}.generating'
    line = f'removed {name}, an unfinished snapshot'

    def plant(saved, content):
        realm.restore(saved)
        (realm.data / 'control-db' / name).write_bytes(content)

    contents = [b'', whole[:len(whole) // 2], bytes(len(whole))]
    cases = [(saved, content) for saved in [realm.saved, opened] for content in contents]
    for number, case in enumerate(cases, 1):
        plant(*case)
        said = realm.convert('--check')
        assert said.count('takes the new rules') == 2 and said.count(line) == 1, said
        plant(*case)
        realm.require(new=False)
        assert realm.log_text().count(line) == number


def commits(log):
    """The first transaction of each commit in a log, and where the commit begins."""
    at = 10
    while at + 22 <= len(log):
        first, _, _, size = struct.unpack_from('<QQHI', log, at)
        yield first, at
        at += 26 + size


def damaged_logs(realm):
    """Damage in what was saved long ago. Every Host leaves out what follows it, or does not open the Shard."""
    realm.restore()
    realm.env = {}
    realm.start()
    before = realm.logs()
    for value in range(100):
        realm.call('put', [value], 'north')
    realm.stop()
    saved = realm.saved.with_name('damaged')
    shutil.copytree(realm.data, saved)
    path, whole = max(realm.logs().items(), key=lambda log: len(log[1]) - len(before.get(log[0], b'')))
    found = list(commits(whole))

    def damage(number, offset, value):
        log = bytearray(whole)
        at = found[-number][1] + offset
        log[at:at + len(value)] = value
        (saved / path).write_bytes(log)
        realm.restore(saved)
        return f': the log is damaged after transaction {found[-number][0] - 1}. '

    def left(native):
        realm.env = realm.native_env if native else {}
        realm.start()
        rows = realm.rows('SELECT * FROM saved', 'north')
        realm.stop()
        return sorted(rows)

    line = damage(4, 22, b'\xff' * 8)
    files = realm.files()
    assert 'north' + line in realm.convert('--check') and realm.files() == files
    kept = left(native=False)
    assert 95 < len(kept) < 103 and line in realm.log_text(), len(kept)
    realm.restore(saved)
    assert 'north' + line in realm.convert()
    assert left(native=True) == kept

    # The index of the log shows the engine that the log goes on after this place.
    damage(90, 18, struct.pack('<I', 1 << 24))
    files = realm.files()
    for options in [['--check'], []]:
        refused(lambda: realm.convert(*options), 'north: it does not open')
        assert realm.files() == files

    # The last commit is not whole, as after a power cut. Old data after it can look like many large commits, and
    # the check of each one would take minutes.
    false = struct.pack('<QQHI', found[-1][0], 0, 1, 1 << 21) * 200_000
    for rest in [b'', false]:
        (saved / path).write_bytes(whole[:-7] + rest)
        realm.restore(saved)
        assert 'is damaged' not in realm.convert('--check')


def failed_save(realm):
    """The disk takes no more of a log. The Realm must not count as converted then."""
    realm.restore()
    before = min(map(len, realm.logs().values()))
    realm.convert()
    after = min(map(len, realm.logs().values()))
    # The engine ends the process if it cannot write the change. But it keeps the last 128 KiB in a buffer, and
    # goes on if it cannot write those.
    def convert(limit, message):
        done = subprocess.run(**realm.command(), stderr=subprocess.PIPE, timeout=60, restore_signals=False,
                              preexec_fn=lambda: resource.setrlimit(resource.RLIMIT_FSIZE, (limit, limit)))
        assert done.returncode and message in done.stderr, done

    for limit, message in [(before + 1000, 'not every Shard was saved'), (after - 1, 'north was not saved')]:
        realm.restore()
        convert(limit, message)
        assert recovered(realm) == 0

    # The second run begins a new file of the log, and the first save into it does not fit either.
    realm.restore()
    convert(before + 1000, 'not every Shard was saved')
    convert(after - before - 100, 'north was not saved')
    assert 'has only the start of its first save' in realm.convert()
    realm.require(new=True)


def stuck(realm):
    """No publish replaces rules that fail every save, and the stop fails too. `convert` works after it."""
    realm.restore()
    realm.env = realm.native_env
    realm.start()
    new = realm.images['new']
    for name in SHARDS:
        token = realm.plan(new, name)['token']
        refused(lambda: realm.install(new, name, token), 'the running rules could not save, so they were not replaced')
    realm.stop()
    unsaved = realm.data / 'unsaved'
    assert realm.process.returncode == 1 and unsaved.is_file()
    assert realm.convert().count(': has the new rules') == 2
    realm.require(new=True)
    assert not unsaved.exists()


def small_disk(realm):
    """The disk must have less than 64 MiB. The command asks for that and for all that the logs grow by, also for the
    rows of a table that gets a new column."""
    realm.restore()
    realm.env = realm.old_env
    realm.start()
    realm.call('fill', [1 << 18], 'north')
    realm.stop()
    data, realm.data = realm.data, Path(os.environ['LYRACORE_SMALL_DISK']) / 'data'
    shutil.rmtree(realm.data, ignore_errors=True)
    shutil.copytree(data, realm.data)
    error = refuses(realm, realm.convert, 'MiB and run the command again.\nNothing was changed.')
    assert realm.convert('--check').count('takes the new rules') == 2
    realm.data = data
    before = sum(map(len, realm.logs().values()))
    realm.convert()
    grown = sum(map(len, realm.logs().values())) - before
    needed = int(re.search(r'the change needs (\d+) MiB', error)[1])
    assert grown > 12 << 18 and needed > 64 + (grown >> 20), (grown, needed)


if __name__ == '__main__':
    target = Path(os.environ['CARGO_TARGET_DIR']).resolve()
    with tempfile.TemporaryDirectory(dir=target) as tmp:
        root = Path(tmp)
        found = dict(images(Path(sys.argv[1]).resolve(), target, root))
        realm = Realm(target / 'debug/spacetimedb-standalone', root, found)
        module = [refusals, unconverted, players, conversion, realm_record, unfinished_snapshots, interruptions, kills,
                  torn_writes, cut_first_saves, damaged_logs, failed_save]
        native = [refusals, stuck, conversion, realm_record, interruptions]
        small = [small_disk] if 'LYRACORE_SMALL_DISK' in os.environ else []
        try:
            for old, status, checks in [('old', 0, module), ('stuck', 1, native)]:
                realm.begin(old, status)
                for check in checks + small:
                    check(realm)
                    print(f'{old} rules: {check.__name__} passed', flush=True)
        except BaseException:
            print(realm.log_text()[-5000:], file=sys.stderr)
            raise
        finally:
            realm.stop()
            realm.log.close()
