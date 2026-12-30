"""Checks that rows of a Volatile Table reach subscribers and nothing on disk, that every Shard Start
finds the table empty while the durable rows written beside them are intact, and that a Module which
could not start its Shard is refused."""

import base64
from contextlib import contextmanager
import json
import re
import secrets
import socket

from host import SETTLE_SECONDS
import retention
import stored_tables

CURSOR = 'game_creature_tick_cursor'
STORED = f'volatile_{CURSOR}'
WRITE = 'debug_set_money_and_creature_tick'
# At any interval but its own the creature pass leaves the tick alone.
IDLE_TICK_MS = 600_000


def check(host):
    # The Shard Start alone inserts the tick, so the row shows that the first publish ran it.
    assert len(ticks(host)) == 1, 'the first publish did not start the Shard'
    for reducer in ('native_shard_start', 'native_shard_publish'):
        refuses(lambda: host.call(reducer, [[STORED]]), 'only the Host may call this')
    check_refused_modules(host)

    first = host.character('Volatile')
    host.call('debug_rearm_creature_tick', [IDLE_TICK_MS])
    check_delivery(host, first)
    # A publish starts the Shard again if its last start committed and what follows a start then failed.
    write(host, first)
    host.call('debug_start_shard')
    assert ticks(host) == [0], 'a second start kept a row of the first'

    character, volatile = table_ids(host)
    money, _ = write(host, first)
    _, segments = retention.history(host)
    logged = logged_tables(host, segments)
    assert character in logged[WRITE] and not volatile & set().union(*logged.values()), logged
    check_start(host, {first: money}, 'a kill', host.restart)

    money, _ = write(host, first)
    assert host.process.poll() is None, 'the Host stopped by itself'
    host.stop()
    # The Host ends itself with 0 once every Shard has stopped. `stop` kills a Host that takes too long.
    assert host.process.returncode == 0, host.process.returncode
    check_start(host, {first: money}, 'SIGTERM', host.restart)

    money, tick = write(host, first)
    snapshots, segments = retention.history(host)
    retention.rotate_log(host, 33)
    # A publish of native rules stops the Shard and starts it again.
    assert ticks(host) == [0 if host.native else tick], 'a publish left another tick than expected'
    # Once this write is on disk, so is the segment that the last publish began.
    host.call('debug_rearm_creature_tick', [IDLE_TICK_MS])
    host.wait_until(lambda: last_segment_follows_a_snapshot(host), 'the last publish left no snapshot')
    snapshots, segments = retention.shortened_history(host, [*snapshots, *segments])
    logged = logged_tables(host, segments)
    assert not {character, *volatile} & set().union(*logged.values()), logged
    for snapshot in snapshots:
        captured = stored_tables.snapshot_tables(snapshot)
        assert character in captured and not volatile & captured, snapshot

    # The snapshots alone hold the first Character's money, and the log alone holds the second Character.
    # So with the newest snapshot damaged the first money can come only from the older one, and the Host
    # must replay on top of it the last publish and the transactions after that.
    second = host.character('Logged')
    logged_money, _ = write(host, second)
    assert retention.history(host)[0] == snapshots, 'a new snapshot holds the second Character'
    invalid = retention.invalid_snapshots(host)
    check_start(host, {first: money, second: logged_money}, 'damage to the newest snapshot',
        lambda: host.restart(lambda: retention.damage_latest_snapshot(host)))
    assert [path.stem for path in retention.invalid_snapshots(host) - invalid] == [snapshots[-1].stem]

    host.call('debug_rearm_creature_tick', [125])
    host.wait_until(lambda: ticks(host) > [0], 'the creature pass did not advance the tick')


def refuses(attempt, reason):
    try:
        attempt()
    except RuntimeError as error:
        assert reason in str(error), error
    else:
        raise AssertionError(f'the Host accepted what it should refuse with "{reason}"')


def check_refused_modules(host):
    """Changes a name in the compiled Module, where every way to declare a table or a reducer ends up."""
    replicas = sorted(host.data.glob('replicas/*'))
    assert len(replicas) == 1, replicas
    unlisted = STORED[:-1] + 'x'
    for number, (name, changed, reason) in enumerate((
            (STORED, unlisted, f'`{unlisted}` is volatile and not listed'),
            ('native_shard_start', 'native_shard_starx', 'the module must declare `native_shard_start`'),
            ('native_shard_stop', 'native_shard_stox', 'the module must declare `native_shard_stop`'))):
        module = host.module.read_bytes()
        assert name.encode() in module
        module = module.replace(name.encode(), changed.encode())
        refuses(lambda: host.publish(module), reason)
        # The first publish registers the database's name before it tries the Module.
        new = f'{host.database}-refused-{number}'
        refuses(lambda: host.publish(module, new), reason)
        refuses(lambda: host.request(f'/v1/database/{new}'), 'No such database')
    assert sorted(host.data.glob('replicas/*')) == replicas, 'a refused first publish left a replica'
    assert len(ticks(host)) == 1, 'a refused publish changed the running Shard'


def check_start(host, money, cause, restart):
    restart()
    kept = dict(host.rows('SELECT guid, money FROM game_character'))
    assert {guid: kept.get(guid) for guid in money} == money, cause
    assert ticks(host) == [0], f'{cause} did not empty the table and start the Shard'


def check_delivery(host, guid):
    """A subscriber that waits for transactions to reach the disk still gets each change."""
    [before] = ticks(host)
    with subscription(host) as changes:
        assert next(changes) == ([], [before])
        host.sql(f'DELETE FROM {CURSOR} WHERE id = 0')
        assert next(changes) == ([before], [])
        host.call('debug_start_shard')
        assert next(changes) == ([], [0])
        _, tick = write(host, guid)
        assert next(changes) == ([0], [tick])
        host.sql(f'UPDATE {CURSOR} SET tick = {tick + 1} WHERE id = 0')
        assert next(changes) == ([tick], [tick + 1])


def table_ids(host):
    """The ids of the Character table and of every table that the Host reported as volatile."""
    ids = {name: table for table, name in host.rows('SELECT table_id, table_name FROM st_table')}
    reports = re.findall(r'`native_shard_start` took .* volatile tables: (\[.*\])', host.log_text())
    volatile = json.loads(reports[-1])
    assert STORED in volatile, volatile
    return ids['game_character'], {ids[name] for name in volatile}


def last_segment_follows_a_snapshot(host):
    snapshots, segments = retention.history(host)
    return int(segments[-1].name.split('.')[0]) <= int(snapshots[-1].stem) + 1


def write(host, guid):
    """Changes a Character's money and the tick in one transaction, which is on disk when this returns."""
    money, tick = secrets.randbelow(1 << 30), secrets.randbelow(1 << 30) + 1
    host.call(WRITE, [guid, money, tick])
    return money, tick


def ticks(host):
    return [tick for [tick] in host.rows(f'SELECT tick FROM {CURSOR}')]


def logged_tables(host, segments):
    """Maps each reducer in the log segments to the tables its transactions changed."""
    logged = {}
    for reducer, tables in stored_tables.logged_transactions(segments, stored_tables.row_layouts(host)):
        logged.setdefault(reducer, set()).update(tables)
    return logged


@contextmanager
def subscription(host):
    """Subscribes to the tick. Yields an iterator over the ticks that each message deletes and inserts."""
    with subscribe(host, [f'SELECT * FROM {CURSOR}']) as stream:
        yield read_changes(stream)


@contextmanager
def subscribe(host, queries):
    with (socket.create_connection(('127.0.0.1', host.http_port), timeout=SETTLE_SECONDS) as connection,
          connection.makefile('rb') as stream):
        connection.sendall('\r\n'.join((
            f'GET /v1/database/{host.database}/subscribe?compression=None&confirmed=true HTTP/1.1',
            f'Host: 127.0.0.1:{host.http_port}',
            'Connection: Upgrade',
            'Upgrade: websocket',
            'Sec-WebSocket-Version: 13',
            f'Sec-WebSocket-Key: {base64.b64encode(secrets.token_bytes(16)).decode()}',
            'Sec-WebSocket-Protocol: v1.json.spacetimedb',
            f'Authorization: Bearer {host.token}',
            '', '')).encode())
        status = stream.readline()
        assert b' 101 ' in status, status
        while stream.readline().strip():
            pass
        request = json.dumps({'Subscribe': {'query_strings': queries, 'request_id': 0}}).encode()
        # One masked text frame; a mask of zeros leaves the text as it is.
        size = bytes([0x80 | len(request)]) if len(request) < 126 else b'\xfe' + len(request).to_bytes(2, 'big')
        connection.sendall(b'\x81' + size + bytes(4) + request)
        yield stream


def read_changes(stream):
    # The full `TransactionUpdate` goes only to a subscriber that called the reducer itself.
    updates = {'InitialSubscription': 'database_update', 'TransactionUpdateLight': 'update'}
    while True:
        [(kind, body)] = json.loads(read_text(stream)).items()
        if kind == 'IdentityToken':
            continue
        [table] = body[updates[kind]]['tables']
        assert table['table_name'] == STORED, table['table_name']
        rows = {side: [json.loads(row) for change in table['updates'] for row in change[side]]
            for side in ('deletes', 'inserts')}
        yield tuple([row['tick'] if isinstance(row, dict) else row[1] for row in rows[side]]
            for side in ('deletes', 'inserts'))


def read_text(stream):
    text = b''
    while True:
        first, length = stream.read(2)
        if length >= 126:
            length = int.from_bytes(stream.read(2 if length == 126 else 8), 'big')
        payload = stream.read(length)
        opcode = first & 0x0f
        assert opcode != 8, f'the Host closed the subscription: {payload[2:]}'
        if opcode <= 1:
            text += payload
            if first & 0x80:
                return text
