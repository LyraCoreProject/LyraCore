import contextlib
import json
import re
import socket
import struct
import threading
import time

from headless import AUTH_CHALLENGE, read_exact

PING, PONG = 0x1dc, 0x1dd
STOP_MOVING = 0xb7
# From native-host/src/limits.rs. Requests and movement refill at the same rate.
PER_SECOND = 200
ADDRESS_CONNECTIONS = 100
FLOOD_SECONDS = 5


def check(host):
    """One client sends as fast as the Host reads. A normal client beside it keeps its response times."""
    # Headless Clients skip the intro and expect disconnect cleanup at once.
    host.call('native_set_world_settings', ['Welcome to LyraCore.', True, 1, False])
    normal = host.enter_world('Normal', at=(0, 0, 0, 0))
    quiet, _ = response_times(normal, until=after(3))
    result = {'check': 'client_limits', 'quiet': summary(quiet)}
    for name, limit, packet in [
            ('Asker', 'request', lambda step: (PING, struct.pack('<II', step, 0))),
            ('Mover', 'movement', lambda step: (STOP_MOVING, struct.pack('<IIffffI', 0, step + 1, 5, 0, 0, 0, 0)))]:
        with flood(host.enter_world(name, at=(0, 5, 0, 0)), packet) as answers:
            line = re.compile(f'Account {name.upper()} reached its {limit} limit')
            deadline = after(30)
            burst, _ = response_times(normal, until=lambda: line.search(host.log_text()) or deadline())
            assert line.search(host.log_text()), f'{name} never reached the {limit} limit'
            started, answered = time.monotonic(), len(answers)
            slowed, received = response_times(normal, until=after(FLOOD_SECONDS))
            elapsed = time.monotonic() - started
            # The Host relays each stop to the normal client, and answers each ping.
            handled = (sum(opcode == STOP_MOVING for opcode, _ in received) if limit == 'movement'
                       else len(answers) - answered)
        result[limit] = {'burst': summary(burst), 'slowed': summary(slowed), 'handled_per_second': round(handled / elapsed)}
        assert 0 < handled <= PER_SECOND * elapsed * 1.25, result
        for times in (burst, slowed):
            assert percentile(times, 0.95) <= max(0.05, 3 * percentile(quiet, 0.95)), result
        assert len(line.findall(host.log_text())) == 1, 'the Host repeated the log line within a minute'
    assert 'Account NORMAL reached' not in host.log_text(), 'the normal client reached a limit'
    print(json.dumps(result, indent=2))


def check_addresses(host):
    """An address other than loopback holds a bounded number of connections. The next one is closed."""
    held = [open_world(host) for _ in range(ADDRESS_CONNECTIONS)]
    try:
        assert all(challenged(connection) for connection in held)
        for _ in range(3):
            with contextlib.closing(open_world(host)) as refused:
                assert not challenged(refused), 'the address opened more connections than its limit'
        line = f'address {host.game_address} reached its connection limit on the World port'
        host.wait_until(lambda: line in host.log_text(), 'no log line names the address')
        assert host.log_text().count(line) == 1, 'the Host repeated the log line within a minute'
    finally:
        for connection in held:
            connection.close()

    def reopened():
        with contextlib.closing(open_world(host)) as connection:
            return challenged(connection)

    host.wait_until(reopened, 'the address stayed refused after its connections closed')


def open_world(host):
    return socket.create_connection((host.game_address, host.world_port), timeout=10)


def challenged(connection):
    try:
        return read_exact(connection, 4) == AUTH_CHALLENGE
    except (EOFError, ConnectionResetError):
        return False


def after(seconds):
    end = time.monotonic() + seconds
    return lambda: time.monotonic() >= end


def response_times(client, until):
    """Pings at the pace of a busy player until `until()`. Returns the round trips and every other packet."""
    times, packets = [], []
    while not until():
        started = time.monotonic()
        packets += client.collect()
        times.append(time.monotonic() - started)
        time.sleep(0.03)
    return times, packets


def percentile(times, fraction):
    return sorted(times)[int((len(times) - 1) * fraction)]


def summary(times):
    return {'responses': len(times), 'median_ms': round(percentile(times, 0.5) * 1000, 2),
            'p95_ms': round(percentile(times, 0.95) * 1000, 2), 'max_ms': round(max(times) * 1000, 2)}


@contextlib.contextmanager
def flood(client, packet):
    """Sends `packet(step)` from a thread without a pause. Yields the growing list of pongs."""
    client.socket.settimeout(60)
    # Closing then drops what the Host has not read, so the World Session ends at once.
    client.socket.setsockopt(socket.SOL_SOCKET, socket.SO_LINGER, struct.pack('ii', 1, 0))
    pongs = []

    def send():
        step = 0
        with contextlib.suppress(OSError):
            while True:
                client.send(*packet(step))
                step += 1

    def drain():
        with contextlib.suppress(OSError, EOFError):
            while True:
                opcode, body = client.read()
                if opcode == PONG:
                    pongs.append(body)

    threads = [threading.Thread(target=target, daemon=True) for target in (send, drain)]
    for thread in threads:
        thread.start()
    try:
        yield pongs
        assert all(thread.is_alive() for thread in threads), 'the Host closed the client that it slowed down'
    finally:
        with contextlib.suppress(OSError):
            client.socket.shutdown(socket.SHUT_RD)
        client.close()
        for thread in threads:
            thread.join(timeout=5)
