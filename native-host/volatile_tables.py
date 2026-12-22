"""Checks that rows of a Volatile Table reach subscribers and nothing on disk, and that every Shard
start finds the table empty while the durable rows written beside them are intact."""

import base64
from itertools import islice
import json
import secrets
import socket

from host import SETTLE_SECONDS
import retention

CURSOR = 'game_creature_tick_cursor'
# The creature pass counts up from a tick with this many zero low bits, so the bytes above them hold.
COUNTING_BITS = 24


def check(host):
    guid = host.character('Volatile')
    try:
        host.call('native_shard_start')
    except RuntimeError as error:
        assert 'only the Host starts a Shard' in str(error), error
    else:
        raise AssertionError('the Operator started the Shard')

    host.wait_until(lambda: ticks(host), 'the creature pass did not insert its tick')
    with socket.create_connection(('127.0.0.1', host.http_port), timeout=SETTLE_SECONDS) as connection:
        updates = subscribe(host, connection)
        kind, inserted = next(update for update in updates if update[1])
        assert kind == 'InitialSubscription' and len(inserted) == 1, (kind, inserted)
        money, tick = write(host, guid)
        assert any(tick in inserted for _, inserted in islice(updates, 1000)), 'no update carried the tick'

    check_start(host, guid, money, 'a kill', host.restart)
    money, _ = write(host, guid)
    host.stop()
    check_start(host, guid, money, 'a clean stop', host.restart)

    money, tick = write(host, guid)
    starts = shard_starts(host)
    retention.rotate_log(host, 33)
    captured = host.wait_until(lambda: snapshots_with(host, money.to_bytes(4, 'little')),
        'two snapshots did not capture the durable row', timeout=60, interval=0.5)
    _, segments = retention.history(host)
    assert not [path for path in (*captured, *segments) if holds(path, tick_bytes(tick))]
    [current] = ticks(host)
    assert current >> COUNTING_BITS == tick >> COUNTING_BITS and shard_starts(host) == starts, \
        'publishing a Module over a running Shard started it again'
    check_start(host, guid, money, 'a publish', host.restart)

    money, _ = write(host, guid)
    invalid = retention.invalid_snapshots(host)
    check_start(host, guid, money, 'damage to the newest snapshot',
        lambda: host.restart(lambda: retention.damage_latest_snapshot(host)))
    assert retention.invalid_snapshots(host) - invalid


def check_start(host, guid, money, cause, restart):
    """`native_shard_start` refuses a Volatile Table that holds rows, so its success shows an empty one."""
    starts = shard_starts(host)
    restart()
    assert host.rows(f'SELECT money FROM game_character WHERE guid = {guid}') == [[money]], cause
    host.wait_until(lambda: shard_starts(host) == starts + 1, f'the Shard did not start after {cause}')
    [first] = host.wait_until(lambda: ticks(host), f'the creature pass did not insert its tick after {cause}')
    assert first < 1 << COUNTING_BITS, f'the tick survived {cause}'
    host.wait_until(lambda: ticks(host) > [first], f'the creature pass did not advance after {cause}')


def write(host, guid):
    """Changes a Character's money and the tick in one transaction. Returns both once the log has it."""
    money = secrets.randbelow(1 << 30) + (1 << COUNTING_BITS)
    tick = (secrets.randbits(39) | 1 << 39) << COUNTING_BITS
    complement = tick ^ (1 << 64) - 1
    host.call('debug_set_money_and_creature_tick', [guid, money, complement])

    def logged(pattern):
        _, segments = retention.history(host)
        return any(holds(segment, pattern) for segment in segments)

    host.wait_until(lambda: logged(tick_bytes(complement)), 'the log does not hold the transaction', interval=0.5)
    assert not logged(tick_bytes(tick)), 'the log holds the volatile row'
    return money, tick


def tick_bytes(tick):
    return tick.to_bytes(8, 'little')[COUNTING_BITS // 8:]


def ticks(host):
    return [tick for [tick] in host.rows(f'SELECT tick FROM {CURSOR}')]


def shard_starts(host):
    return host.log_text().count('`native_shard_start` took')


def holds(path, pattern):
    files = [file for file in path.rglob('*') if file.is_file()] if path.is_dir() else [path]
    try:
        return any(pattern in file.read_bytes() for file in files)
    except FileNotFoundError:  # Retention removed it.
        return False


def snapshots_with(host, pattern):
    snapshots, _ = retention.history(host)
    return snapshots if len(snapshots) == 2 and all(holds(snapshot, pattern) for snapshot in snapshots) else None


def subscribe(host, connection):
    """Subscribes to the tick. Yields each message's kind and the ticks it inserts."""
    connection.sendall('\r\n'.join((
        f'GET /v1/database/{host.database}/subscribe?compression=None HTTP/1.1',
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
    while True:
        [(kind, body)] = json.loads(read_text(stream)).items()
        update = body.get('database_update') or body.get('update') or body.get('status', {}).get('Committed') or {}
        rows = [json.loads(row) for table in update.get('tables', ()) for change in table['updates']
            for row in change['inserts']]
        yield kind, [row['tick'] if isinstance(row, dict) else row[1] for row in rows]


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
