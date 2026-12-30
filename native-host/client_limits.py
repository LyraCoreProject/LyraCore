from collections import namedtuple
import contextlib
import json
import re
import socket
import struct
import threading
import time

from headless import AUTH_CHALLENGE, read_exact
from unit_bench import DURATION, parse_metrics, total

PING, PONG = 0x1dc, 0x1dd
STOP_MOVING = 0xb7
# From native-host/src/limits.rs. Requests and movement refill at the same rate.
PER_SECOND = 200
ADDRESS_CONNECTIONS = 100
QUIET_SECONDS, FLOOD_SECONDS = 3, 5
DRAIN_SECONDS = 120
FEWEST_ANSWERS = 20
# A player does not notice an answer that comes this soon.
UNNOTICED_SECONDS = 0.1

Answer = namedtuple('Answer', 'seconds finished stops')


def check(host):
    """One client sends as fast as the Host reads. A normal client beside it keeps its response times."""
    # Headless Clients skip the intro and expect disconnect cleanup at once.
    host.call('native_set_world_settings', ['Welcome to LyraCore.', True, 1, False])
    result = {'check': 'client_limits'}
    with Observer(host.enter_world('Normal', at=(0, 0, 0, 0))) as normal:
        quiet = normal.watch(QUIET_SECONDS)
        result['quiet'] = summary(quiet)
        for name, limit, packet in [
                ('Asker', 'request', lambda step: (PING, struct.pack('<II', step, 0))),
                ('Mover', 'movement', lambda step: (STOP_MOVING, struct.pack('<IIffffI', 0, step + 1, 5, 0, 0, 0, 0)))]:
            flooder = host.enter_world(name, at=(0, 5, 0, 0))
            line = re.compile(f'Account {name.upper()} reached its {limit} limit')
            before = len(normal.answers)
            with flood(flooder, packet) as answered:
                host.wait_until(lambda: line.search(host.log_text()), f'{name} never reached the {limit} limit')
                normal.watch(1)
                burst = normal.answers[before:]
                if limit == 'request':
                    answered.clear()
                    slowed, per_second = watch_requests(host, normal)
                    assert answered.is_set(), 'the Host stopped answering pings'
                else:
                    # Normal sees the stops and the pongs that bound this window on the same socket.
                    slowed = normal.watch(FLOOD_SECONDS)
                    per_second = sum(answer.stops for answer in slowed) / (slowed[-1].finished - burst[-1].finished)
            result[limit] = {'burst': summary(burst), 'slowed': summary(slowed), 'handled_per_second': round(per_second)}
            assert 0 < per_second <= PER_SECOND * 1.25, result
            for answers in (burst, slowed):
                assert slow_answer(answers) <= max(UNNOTICED_SECONDS, 3 * slow_answer(quiet)), result
            assert len(line.findall(host.log_text())) == 1, 'the Host repeated the log line within a minute'
    assert 'Account NORMAL reached' not in host.log_text(), 'the normal client reached a limit'
    # The Host still handles what it received, at PER_SECOND. A full receive queue holds thousands of pings.
    host.wait_until(lambda: len(host.rows('SELECT account_id FROM game_native_player')) <= 1,
                    'a flooding client stayed in the world', timeout=DRAIN_SECONDS)
    print(json.dumps(result, indent=2))


def watch_requests(host, normal):
    """Measures the pings the Host handles while Normal watches the slowed client."""
    database = host.identity()['__identity__'].removeprefix('0x').lower()

    def sample():
        # Only Asker and Normal send requests here. Normal has at most one ping in flight.
        data = host.request('/v1/metrics')
        at, observed = time.monotonic(), len(normal.answers)
        calls = total(parse_metrics(data.decode()), f'{DURATION}_count', database, reducer='native_world_receive')
        return at, calls - observed

    started, first = sample()
    slowed = normal.watch(FLOOD_SECONDS)
    ended, last = sample()
    return slowed, (last - first) / (ended - started)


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


class Observer:
    """Pings from a thread at the pace of a busy player and records every Answer: its round trip, when it
    finished, and how many relayed stops came with it."""

    def __init__(self, client):
        self.client = client
        self.answers = []
        self.stopping = threading.Event()
        self.thread = threading.Thread(target=self.ping, daemon=True)

    def __enter__(self):
        self.thread.start()
        return self

    def __exit__(self, *_):
        self.stopping.set()
        self.thread.join(timeout=15)

    def ping(self):
        while not self.stopping.wait(0.03):
            started = time.monotonic()
            stops = sum(opcode == STOP_MOVING for opcode, _ in self.client.collect())
            finished = time.monotonic()
            self.answers.append(Answer(finished - started, finished, stops))

    def watch(self, seconds):
        """Returns the answers of the next `seconds`, and at least FEWEST_ANSWERS."""
        first, end = len(self.answers), time.monotonic() + seconds
        while time.monotonic() < end or len(self.answers) < first + FEWEST_ANSWERS:
            assert self.thread.is_alive(), 'the normal client lost its connection'
            assert time.monotonic() < end + 30, 'the normal client got too few answers'
            time.sleep(0.01)
        return self.answers[first:]


def slow_answer(answers):
    """The 95th percentile, or the slowest of fewer than 100 answers."""
    times = sorted(answer.seconds for answer in answers)
    return times[-1] if len(times) < 100 else times[int(len(times) * 0.95)]


def summary(answers):
    times = sorted(answer.seconds for answer in answers)
    return {'answers': len(times), 'median_ms': round(times[len(times) // 2] * 1000, 2),
            'slow_ms': round(slow_answer(answers) * 1000, 2), 'max_ms': round(times[-1] * 1000, 2)}


@contextlib.contextmanager
def flood(client, packet):
    """Sends `packet(step)` from a thread without a pause. Signals when a pong arrives."""
    client.socket.settimeout(60)
    # Reset the connection on close, even with a full send buffer.
    client.socket.setsockopt(socket.SOL_SOCKET, socket.SO_LINGER, struct.pack('ii', 1, 0))
    answered = threading.Event()

    def send():
        step = 0
        with contextlib.suppress(OSError):
            while True:
                client.send(*packet(step))
                step += 1

    def drain():
        with contextlib.suppress(OSError, EOFError):
            while True:
                opcode, _ = client.read()
                if opcode == PONG:
                    answered.set()

    threads = [threading.Thread(target=target, daemon=True) for target in (send, drain)]
    for thread in threads:
        thread.start()
    try:
        yield answered
        assert all(thread.is_alive() for thread in threads), 'the Host closed the client that it slowed down'
    finally:
        with contextlib.suppress(OSError):
            # Wake both threads. A sender waiting in poll can keep the socket open past close().
            client.socket.shutdown(socket.SHUT_RDWR)
        client.close()
        for thread in threads:
            thread.join(timeout=5)
