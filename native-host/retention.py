import os
import re
import struct
import time
from unittest.mock import patch

import reload

CONFIG = '[commitlog]\nmax-segment-size = 33554432\n'


def check(host):
    reload.run(host)
    host.await_empty('game_native_player')
    check_cleanup(host)

    host.restart(dev=False)
    old_snapshots, old_segments = history(host)
    rotate_log(host, 21)
    check_cleanup(host, [*old_snapshots, old_segments[0]])

    with patch.dict(os.environ, LYRACORE_KEEP_FULL_HISTORY='1'):
        host.restart()
    check_full_history(host)


def rotate_log(host, first):
    wasm = host.module.read_bytes()
    for iteration in range(first, first + 6):
        section = b'\x13native-reload-check' + bytes([iteration])
        host.publish(wasm + b'\x00' + bytes([len(section)]) + section)


def snapshot_file(path):
    return path / (path.stem + '.snapshot_bsatn')


def history(host):
    snapshots = sorted(path for path in host.data.glob('replicas/*/snapshots/*.snapshot_dir')
        if snapshot_file(path).is_file() and not path.with_suffix('.lock').exists())
    segments = sorted(host.data.glob('replicas/*/clog/*.log'))
    return snapshots, segments


def compressed(path):
    with path.open('rb') as file:
        return file.read(4) == b'\x28\xb5\x2f\xfd'


def check_snapshot_pauses(host, snapshots):
    offsets = {int(path.stem) for path in snapshots}

    def completed():
        entries = re.findall(r'at TX offset (\d+) blocked_us=(\d+) total_us=(\d+) pages=\d+ blobs=\d+', host.log_text())
        if offsets <= {int(offset) for offset, _, _ in entries}:
            return [(int(offset), int(blocked), int(total)) for offset, blocked, total in entries]

    timings = host.wait_until(completed, f'missing snapshot timings for {offsets}', timeout=2)
    for offset, blocked, total in timings:
        assert blocked <= total
        assert blocked < 50_000, f'snapshot {offset} blocked reducers for {blocked} us (total {total} us)'
    print(f'Maximum snapshot pause across {len(timings)} snapshots was {max(t[1] for t in timings)} us')


def shortened_history(host, obsolete=()):
    """Waits until the Host keeps two snapshots and a log that starts after the first transaction,
    so that a recovery has to load a snapshot. Returns the snapshots and the log segments."""
    for _ in range(300):
        snapshots, segments = history(host)
        if len(snapshots) == 2 and 1 <= len(segments) <= 4 and not any(path.exists() for path in obsolete):
            older = int(snapshots[0].name.split('.')[0])
            starts = [int(path.name.split('.')[0]) for path in segments]
            if 0 < starts[0] <= older + 1 and (len(starts) == 1 or starts[1] > older + 1):
                return snapshots, segments
        time.sleep(0.1)
    raise AssertionError(f'cleanup did not retain two snapshots and a shortened log: {snapshots}, {segments}')


def check_cleanup(host, obsolete=()):
    snapshots, segments = shortened_history(host, obsolete)
    check_snapshot_pauses(host, snapshots)
    assert not any(compressed(path) for path in segments)
    assert not any(compressed(snapshot_file(path)) for path in snapshots)
    queries = [
        'SELECT program_hash FROM st_module',
        'SELECT id, username FROM game_account',
        'SELECT guid, name, x, y, z, money FROM game_character',
        'SELECT guid, owner_guid, entry, stack_count FROM game_item_instance',
    ]
    expected = [sorted(host.rows(query)) for query in queries]
    assert expected[2] and expected[3]

    def verify():
        for query, rows in zip(queries, expected):
            assert sorted(host.rows(query)) == rows, query
        guid = host.rows("SELECT guid FROM game_character WHERE name = 'Reloadalpha'")[0][0]
        client = host.log_in(guid)
        text = b'Recovered after history cleanup'
        client.send(0x95, struct.pack('<II', 0, 7) + text + b'\0')
        assert any(opcode == 0x96 and text in body for opcode, body in client.collect())
        client.close()
        host.wait_until(lambda: not host.rows('SELECT connection_id FROM game_native_player'),
            'recovery client did not leave the world')

    host.restart()
    verify()
    check_unreadable_snapshots(host, verify)

    invalid = invalid_snapshots(host)
    host.restart(lambda: damage_latest_snapshot(host))
    verify()
    assert invalid_snapshots(host) - invalid


def check_unreadable_snapshots(host, verify):
    """A missing object leaves its snapshot in place, and the Host opens the older one. When no snapshot
    can be read, the Shard stays closed: the log no longer holds its first rows."""
    invalid = invalid_snapshots(host)
    snapshots, _ = shortened_history(host)
    lost = [sorted(path for path in (snapshot / 'objects').rglob('*') if path.is_file())[0] for snapshot in snapshots]
    saved = [path.read_bytes() for path in lost]

    def put_back():
        for path, content in zip(lost, saved):
            path.write_bytes(content)

    host.restart(lost[-1].unlink)
    verify()
    host.process.kill()
    host.process.wait(timeout=10)
    lost[0].unlink()
    log_start = len(host.log_text())
    host.start()
    host.wait_until(lambda: 'No connected snapshot found' in host.log_text()[log_start:],
        'the Host did not report that no snapshot is readable', timeout=60)
    assert not host.answers(), 'a Shard without a readable snapshot answered'
    host.restart(put_back)
    verify()
    assert invalid_snapshots(host) == invalid, 'a read error marked a snapshot invalid'


def invalid_snapshots(host):
    return set(host.data.glob('replicas/*/snapshots/*.invalid_snapshot'))


def damage_latest_snapshot(host):
    current, _ = history(host)
    assert len(current) >= 2
    newest = current[-1] / 'objects'
    older = current[-2] / 'objects'
    common = [(path, older / path.relative_to(newest)) for path in newest.rglob('*')
        if path.is_file() and (older / path.relative_to(newest)).is_file()]
    assert common, 'snapshots have no unchanged objects to test'
    assert all(not os.path.samefile(a, b) for a, b in common), 'retained snapshots share object files'
    object_file, fallback_file = common[0]
    expected = fallback_file.read_bytes()
    with object_file.open('r+b') as damaged:
        damaged.write(b'damaged snapshot object')
        damaged.flush()
        os.fsync(damaged.fileno())
    assert fallback_file.read_bytes() == expected


def check_full_history(host):
    old_snapshots, old_segments = history(host)
    assert old_snapshots and old_segments
    rotate_log(host, 27)
    for _ in range(300):
        snapshots, segments = history(host)
        if (len(snapshots) > 2 and any(compressed(path) for path in old_segments)
                and any(compressed(snapshot_file(path)) for path in old_snapshots)):
            break
        time.sleep(0.1)
    else:
        raise AssertionError('full-history Host did not retain and compress history after rotation')
    assert set(old_snapshots) <= set(snapshots)
    assert set(old_segments) < set(segments)
