import struct
import threading
import time

from headless import creates

HEARTBEAT = 0xee
LOGIN = 0x3d
LOGIN_FAILED = 0x41
CROWD = 50
SILENCE_SECONDS = 90
PING_SECONDS = 30
NEW_WORLD = 0x3e
WORLD_PORT_ACK = 0xdc


def check(host):
    host.call('native_set_world_settings', ['Welcome to LyraCore.', True, 1, False])
    check_crowd(host)
    host.reset()
    check_silence(host)


def check_crowd(host):
    """A crowd enters at once. One client leaves and one is refused, and neither holds up the rest."""
    stayed = host.enter_world('Stayed', at=(0, 0, 0, 0))
    names = [f'Crowd{chr(97 + index // 26)}{chr(97 + index % 26)}' for index in range(CROWD)]
    crowd = [(host.character(name, at=(0, 5, 0, 0)), host.connect(name.upper())) for name in names]
    host.account('REFUSED')
    refused = host.connect('REFUSED')
    for client in [refused, *(client for _, client in crowd)]:
        opcode, body = client.read()
        assert (opcode, body[:1]) == (0x1ee, b'\x0c'), (hex(opcode), body.hex())
    stayed.collect()

    left = crowd.pop(CROWD // 2)
    started = time.monotonic()
    for guid, client in crowd[:CROWD // 2]:
        client.send(LOGIN, struct.pack('<Q', guid))
    left[1].send(LOGIN, struct.pack('<Q', left[0]))
    left[1].close()
    refused.send(LOGIN, struct.pack('<Q', 0xffffff))
    for guid, client in crowd[CROWD // 2:]:
        client.send(LOGIN, struct.pack('<Q', guid))

    guids = {guid for guid, _ in crowd}
    pings, seen = [], set()
    while not guids <= seen:
        pinged = time.monotonic()
        seen.update(creates(stayed.collect()))
        pings.append(time.monotonic() - pinged)
        assert time.monotonic() - started < 20, f'{len(guids - seen)} of {len(guids)} Characters did not enter'
    elapsed = time.monotonic() - started
    print(f'{len(guids)} Characters entered in {elapsed:.2f} s; '
          f'the longest ping of the player who stayed took {max(pings) * 1000:.0f} ms', flush=True)
    # Without turns, a ping waits behind every entry of the crowd.
    assert max(pings) < max(0.25, elapsed / 2), pings
    for guid, client in crowd:
        assert guid in creates(client.collect()), guid
    assert any(opcode == LOGIN_FAILED for opcode, _ in refused.collect())


def check_silence(host):
    """A client that takes output but sends nothing is, to the Host, one whose link is gone. One that loads
    a far teleport is silent for as long and stays."""
    host.account('SELECTING')
    selecting = host.connect('SELECTING')
    assert selecting.read()[0] == 0x1ee
    mover = host.enter_world('Mover', at=(0, 0, 0, 0))
    idle = host.enter_world('Idle', at=(0, 5, 0, 0))
    loading = host.enter_world('Loading', at=(0, 5, 0, 0))
    host.call('debug_teleport', [loading.guid, 1, 20, 0, 0, 0])
    assert any(opcode == NEW_WORLD for opcode, _ in loading.collect(auto_ack=False))
    silent = host.enter_world('Silent', at=(0, 5, 0, 0))
    silent.socket.settimeout(30)
    started = time.monotonic()
    received = []
    closed = threading.Event()

    def listen():
        try:
            while True:
                silent.read()
                received.append(time.monotonic() - started)
        except OSError:
            pass
        except EOFError:
            closed.set()

    listener = threading.Thread(target=listen)
    listener.start()
    pinged = started
    step = 0
    while time.monotonic() - started < SILENCE_SECONDS + 10 and not closed.is_set():
        step += 1
        mover.send(HEARTBEAT, struct.pack('<IIffffI', 0, step * 1000, step % 5, 0, 0, 0, 0))
        mover.collect()
        if time.monotonic() - pinged >= PING_SECONDS:
            pinged = time.monotonic()
            for client in (idle, selecting):
                client.collect()
        time.sleep(1)
    elapsed = time.monotonic() - started
    assert closed.is_set(), f'the silent World Session was still open after {elapsed:.0f} s'
    listener.join()
    assert elapsed > SILENCE_SECONDS - 2, f'the silent World Session closed after {elapsed:.0f} s'
    assert received[-1] > SILENCE_SECONDS - 5, f'the Host sent nothing after {received[-1]:.0f} s'
    time.sleep(5)
    for client in (idle, selecting):
        client.collect()
    loading.send(WORLD_PORT_ACK)
    assert loading.guid in creates(loading.collect()), 'the far teleport did not finish'
    host.wait_until(lambda: sorted(host.rows('SELECT character_guid FROM game_native_player'))
                    == sorted([[mover.guid], [idle.guid], [loading.guid]]), 'the silent World Session did not end alone')
