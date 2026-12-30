"""Run Peer Calls through two Shards in a single standalone Host."""
from concurrent.futures import ThreadPoolExecutor
import hashlib
import json
import os
from pathlib import Path
import shutil
import signal
import subprocess
import sys
import tempfile

from life import HERE, Shard, refused
from unit_bench import parse_metrics

A, B = 'north', 'south'


def images(bindings, target, root):
    sample = root / 'sample'
    shutil.copytree(bindings / 'tests/native-module', sample, ignore=shutil.ignore_patterns('target'))
    subprocess.run(['git', 'apply', HERE / 'idc.patch'], cwd=sample, check=True,
                   env=dict(os.environ, GIT_CEILING_DIRECTORIES=str(root)))
    manifest = sample / 'Cargo.toml'
    manifest.write_text(manifest.read_text().replace('path = "../.."', f'path = "{bindings}"'))
    shutil.copyfile(HERE / 'idc.rs', sample / 'src/idc.rs')
    shutil.copyfile(HERE.parents[1] / 'module/src/remote_bindings/peer/mod.rs', sample / 'src/remote.rs')
    platform = next(line.split()[1] for line in subprocess.check_output(
        ['rustc', '-vV'], text=True).splitlines() if line.startswith('host:'))
    suffix = '.dylib' if sys.platform == 'darwin' else '.so'
    build = ['cargo', 'build', '--lib', '--quiet']
    digests = []
    for name in ['outgoing', 'volatile_outgoing']:
        subprocess.run(build, cwd=sample, check=True, env=dict(os.environ, OUTBOX=name))
        image = target / 'debug' / ('libnative_module' + suffix)
        digest = hashlib.sha256(image.read_bytes()).hexdigest()
        directory = root / digest
        directory.mkdir(mode=0o700)
        shutil.copyfile(image, directory / ('rules' + suffix)).chmod(0o500)
        receipt = dict(sha256=digest, abi=1, version=name, platform=platform)
        (directory / 'receipt.json').write_text(json.dumps(receipt))
        digests.append(digest)
    shutil.copyfile(HERE / 'idc_wasm.rs', sample / 'src/lib.rs')
    subprocess.run([*build, '--target', 'wasm32-unknown-unknown'], cwd=sample, check=True)
    return *digests, (target / 'wasm32-unknown-unknown/debug/native_module.wasm').read_bytes()


def history(host, shard, action):
    rows = host.rows(f"SELECT id, kind FROM history WHERE action = '{action}'", shard)
    return [kind for _, kind in sorted(rows)]


def drain(host, shard, table='outgoing'):
    host.wait_until(lambda: not host.rows(f'SELECT id FROM {table}', shard),
                    f'{shard} did not drain {table}', timeout=12)
    assert not host.rows('SELECT seq FROM st_outbound_msg', shard)
    streams = host.rows('SELECT next_seq, ack_prefix FROM st_outbound_stream', shard)
    assert streams and all(seq == ack + 1 for seq, ack in streams), streams


def kill_at(host, source, kind, stage):
    root = host.data.parent
    paused = root / 'paused'
    (root / stage).touch()
    with ThreadPoolExecutor(max_workers=1) as executor:
        sending = executor.submit(host.call, 'send', [[kind], False], source)
        pid = host.wait_until(lambda: paused.exists() and paused.read_text(), f'missed {stage}', timeout=12)
        restarts = host.log_text().count('restart in ')
        os.kill(int(pid), signal.SIGKILL)
        host.wait_until(lambda: host.log_text().count('restart in ') > restarts, 'Host survived SIGKILL')
        host.stop()
        paused.unlink()
        host.start()
        try:
            sending.result()
        except (OSError, RuntimeError):
            pass  # The sender HTTP call can lose its connection at the kill.


def ordered(host):
    host.call('put', [100], A)
    host.call('put', [200], B)
    refused(lambda: host.call('send', [[5, 6], True], A), 'undo send')
    refused(lambda: host.call('erase', database=A))
    for table in ['outgoing', 'history', 'st_outbound_msg', 'st_outbound_stream']:
        assert not host.rows(f'SELECT * FROM {table}', A), table
    host.call('verify', [100], A)
    host.call('verify', [200], B)
    north, south = [7, 15, 9, 8], [6, 4, 5]
    host.call('send', [north, False], A)
    host.call('send', [south, False], B)
    for source, target, kinds in [(A, B, north), (B, A, south)]:
        drain(host, source)
        assert history(host, source, 'send') == history(host, source, 'answer') == kinds
        assert history(host, target, 'receive') == [k for k in kinds if k != 15]
        assert host.rows('SELECT applied_prefix FROM st_inbound_stream', target) == [[len(kinds)]]
        assert host.rows('SELECT seq FROM st_inbound_msg', target) == [[len(kinds)]]
    host.call('verify', [107], A)
    host.call('verify', [206], B)
    host.call('hello', database=A)
    drain(host, A, 'greeting')
    assert history(host, B, 'hello') == [0]
    kill_at(host, A, 20, 'send-20')
    for shard, kinds, value in [(A, north, 107), (B, south, 206)]:
        host.call('empty', database=shard)
        assert host.rows('SELECT value FROM saved', shard) == [[value]]
        assert history(host, shard, 'send') == history(host, shard, 'answer') == kinds
        drain(host, shard)


def callbacks(host):
    sender = host.identity(A)['__identity__'].removeprefix('0x')
    counter = ('spacetime_idc_callback_failures_total', (('database_identity', sender), ('table_name', 'outgoing')))
    sent, answered = [], []
    failures = 0
    for kind, fault in enumerate(['fail', 'prepare', 'panic', 'finish'], 21):
        marker = host.data.parent / fault
        marker.touch()
        pair = [kind, kind + 10]
        host.call('send', [pair, False], A)
        host.wait_until(lambda: not marker.exists(), f'missed {fault}')
        drain(host, A)
        sent.extend(pair)
        if fault == 'finish':
            # A failed finish fences the writer after the callback has committed.
            answered.extend(pair)
        else:
            answered.append(pair[1])
            failures += 1
        assert history(host, A, 'send') == history(host, B, 'receive') == sent, fault
        assert history(host, A, 'answer') == answered, fault
        metrics = parse_metrics(host.request('/v1/metrics').decode())
        assert metrics[counter] == failures, fault
        assert host.log_text().count('on_result answered failed') == failures, fault
        live = 1 if fault in ('panic', 'finish') else len(answered)
        host.call('verify', [live], A)
        host.call('verify', [len(sent)], B)


def pending_reply(host):
    (host.data.parent / 'fail').touch()
    kill_at(host, A, 1, 'rollback')
    host.call('send', [[2], False], A)
    drain(host, A)
    assert history(host, A, 'answer') == history(host, B, 'receive') == [1, 2]
    host.call('verify', [2], A)
    host.call('verify', [1], B)


def transfer(host):
    (host.data.parent / 'crossing').touch()
    host.sql('INSERT INTO traveller (guid, value) VALUES (7, 391)', A)
    host.sql('INSERT INTO inventory (guid, value) VALUES (7, 862)', A)

    def owner(here, away):
        for table, expected in [('traveller', 391), ('inventory', 862)]:
            assert host.rows(f'SELECT * FROM {table}', here) == [[7, expected]]
            assert not host.rows(f'SELECT * FROM {table}', away)
        for shard in [here, away]:
            assert not host.rows('SELECT * FROM arrival', shard)
            assert not host.rows('SELECT * FROM outgoing', shard)

    def recovered(shard):
        rows = host.rows('SELECT id, action FROM history WHERE kind = 0', shard)
        return max(rows)[1]

    # Shard Start sees the saved fences before the IDC actor resumes delivery.
    kill_at(host, A, 13, 'send-13')
    owner(A, B)
    assert (recovered(A), recovered(B)) == ('resident', 'absent')
    source, target = A, B
    sent = {A: [], B: []}

    def arrived(source, target):
        drain(host, source)
        owner(target, source)
        sent[source].extend([13, 14])
        assert history(host, source, 'send') == history(host, source, 'answer') == sent[source]
        assert history(host, target, 'receive') == sent[source]

    for stage, source_state, target_state in [
        ('receive-13', 'departing', 'absent'),
        ('reply-13', 'departing', 'arriving'),
        ('send-14', 'departing', 'arriving'),
        ('answer-13', 'departing', 'arriving'),
        ('receive-14', 'departed', 'arriving'),
        ('reply-14', 'departed', 'resident'),
        ('answer-14', 'departed', 'resident'),
    ]:
        kill_at(host, source, 13, stage)
        arrived(source, target)
        assert (recovered(source), recovered(target)) == (source_state, target_state), stage
        source, target = target, source

    host.call('send', [[13], False], source)
    arrived(source, target)
    kill_at(host, B, 20, 'send-20')
    owner(A, B)


def mixed(host):
    kill_at(host, A, 40, 'reply-41')
    drain(host, A)
    drain(host, B, 'echo')
    assert history(host, A, 'answer') == [40]
    assert host.rows('SELECT kind FROM received', B) == [[40]]
    assert history(host, A, 'receive') == [41]


def check(target, root, native, invalid, wasm):
    for test in [callbacks, pending_reply, ordered, transfer, mixed]:
        run = root / test.__name__
        run.mkdir(mode=0o700)
        for digest in [native, invalid]:
            shutil.copytree(root / digest, run / digest)
        host = Shard(target / 'debug/spacetimedb-standalone', run)
        try:
            host.start()
            host.install(native, A)
            if test == mixed:
                # `publish` puts only native rules on this Host.
                host.request(f'/v1/database/{B}?host_type=Wasm', wasm, 'PUT', 'application/wasm', timeout=25)
            else:
                host.install(native, B)
                host.call('list_peer', [host.identity(A)], B)
            host.call('list_peer', [host.identity(B)], A)
            test(host)
            if test == ordered:
                refused(lambda: host.install(invalid, 'invalid'), 'outbox')
            print(f'{test.__name__} passed', flush=True)
        except BaseException:
            print(host.log_text()[-5000:], file=sys.stderr)
            raise
        finally:
            host.stop()
            host.log.close()


if __name__ == '__main__':
    target = Path(os.environ['CARGO_TARGET_DIR']).resolve()
    with tempfile.TemporaryDirectory(dir=target) as tmp:
        root = Path(tmp)
        check(target, root, *images(Path(sys.argv[1]).resolve(), target, root))
