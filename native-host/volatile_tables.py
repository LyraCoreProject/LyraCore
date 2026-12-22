"""Checks that rows of a Volatile Table reach subscribers and nothing on disk, and that every Shard
Start finds the table empty while the durable rows written beside them are intact."""

import base64
from contextlib import contextmanager
import json
import re
import secrets
import socket

from host import ROOT, SETTLE_SECONDS
import retention
import stored_tables

CURSOR = 'game_creature_tick_cursor'
WRITE = 'debug_set_money_and_creature_tick'


def check(host):
    # The Shard Start alone inserts the tick, so the row shows that the first publish ran it.
    assert len(ticks(host)) == 1, 'the first publish did not start the Shard'
    refuses(host, 'native_shard_start', 'operator only', operator=False)
    refuses(host, 'native_shard_start', 'only the Host starts a Shard')
    refuses(host, 'debug_start_shard', f'`{CURSOR}` holds rows from before this start')

    guid = host.character('Volatile')
    # With its schedule gone the creature pass stops, so only this check and a Shard Start set the tick.
    host.sql('DELETE FROM game_creature_move_schedule')
    check_delivery(host, guid)

    character, volatile = table_ids(host)
    money, _ = write(host, guid)
    _, segments = retention.history(host)
    logged = logged_tables(host, segments)
    assert character in logged[WRITE] and not volatile & set().union(*logged.values()), logged
    check_start(host, guid, money, 'a kill', host.restart)

    money, _ = write(host, guid)
    host.stop()
    check_start(host, guid, money, 'SIGTERM', host.restart)

    money, tick = write(host, guid)
    snapshots, segments = retention.history(host)
    retention.rotate_log(host, 33)
    assert ticks(host) == [tick], 'publishing a Module over a running Shard started it again'
    snapshots, segments = retention.shortened_history(host, [*snapshots, segments[0]])
    assert not volatile & set().union(*logged_tables(host, segments).values())
    for snapshot in snapshots:
        captured = stored_tables.snapshot_tables(snapshot)
        assert character in captured and not volatile & captured, snapshot
    check_start(host, guid, money, 'a publish', host.restart)

    money, _ = write(host, guid)
    invalid = retention.invalid_snapshots(host)
    # The log no longer reaches back to the first transaction, so only the older snapshot can recover the money.
    [_, newest], _ = retention.history(host)
    check_start(host, guid, money, 'damage to the newest snapshot',
        lambda: host.restart(lambda: retention.damage_latest_snapshot(host)))
    assert [path.stem for path in retention.invalid_snapshots(host) - invalid] == [newest.stem]

    host.call('debug_rearm_creature_tick', [125])
    host.wait_until(lambda: ticks(host) > [0], 'the creature pass did not advance the tick')


def refuses(host, reducer, reason, operator=True):
    try:
        host.call(reducer, operator=operator)
    except RuntimeError as error:
        assert reason in str(error), error
    else:
        raise AssertionError(f'`{reducer}` started a running Shard')


def check_start(host, guid, money, cause, restart):
    restart()
    assert host.rows(f'SELECT money FROM game_character WHERE guid = {guid}') == [[money]], cause
    assert ticks(host) == [0], f'{cause} did not empty the table and start the Shard'


def check_delivery(host, guid):
    """A subscriber that waits for transactions to reach the disk still gets each change."""
    [before] = ticks(host)
    with subscription(host) as changes:
        assert next(changes) == ([], [before])
        _, tick = write(host, guid)
        assert next(changes) == ([before], [tick])
        host.sql(f'UPDATE {CURSOR} SET tick = {tick + 1} WHERE id = 0')
        assert next(changes) == ([tick], [tick + 1])
        host.sql(f'DELETE FROM {CURSOR} WHERE id = 0')
        assert next(changes) == ([tick + 1], [])


def table_ids(host):
    """The ids of the Character table and of every table that the Host treats as volatile."""
    ids = {name: table for table, name in host.rows('SELECT table_id, table_name FROM st_table')}
    volatile = {name for name in ids if name.startswith('volatile_')}
    source = (ROOT / 'module/src/shard_start.rs').read_text()
    registered = {f'volatile_{table}' for table in re.findall(r'^    \("(\w+)", ', source, re.MULTILINE)}
    assert volatile == registered, f'the Shard Start knows {registered}, the Host {volatile}'
    return ids['game_character'], {ids[name] for name in volatile}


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
    with socket.create_connection(('127.0.0.1', host.http_port), timeout=SETTLE_SECONDS) as connection:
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
        stream = connection.makefile('rb')
        status = stream.readline()
        assert b' 101 ' in status, status
        while stream.readline().strip():
            pass
        request = json.dumps({'Subscribe': {'query_strings': [f'SELECT * FROM {CURSOR}'], 'request_id': 0}}).encode()
        # One masked text frame; a mask of zeros leaves the text as it is.
        connection.sendall(b'\x81' + bytes([0x80 | len(request)]) + bytes(4) + request)
        yield read_changes(stream)


def read_changes(stream):
    while True:
        [(kind, body)] = json.loads(read_text(stream)).items()
        if kind == 'InitialSubscription':
            update = body['database_update']
        elif kind == 'TransactionUpdate':
            update = body['status']['Committed']
        else:
            continue
        [table] = update['tables']
        assert table['table_name'] == f'volatile_{CURSOR}', table['table_name']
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
