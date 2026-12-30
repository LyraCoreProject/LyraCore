import struct
import threading
import time

from headless import creates

HEARTBEAT = 0xee
CHAR_CREATE = 0x36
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
    stayed = host.enter_world('Stayed', at=(0, 0, 0, 0))
    crowd = [(host.character(name, at=(0, 5, 0, 0)), host.connect(name.upper())) for name in crowd_names()]
    for _, client in crowd:
        admitted(client)
    enter_at_once(host, stayed, crowd)


def check_split_crowd(host):
    """The crowd selects its Characters on the Realm Shard and enters the World Shard by Handoff."""
    world = host.add_database()
    host.call('debug_seed_scenario_fixtures', database=world)
    host.call('native_set_world_settings', ['Welcome to LyraCore.', True, 1, False], database=world)
    host.call('operator_add_peer_shard', [host.identity(world), 'world'])
    host.call('operator_add_peer_shard', [host.identity(), 'realm'], database=world)
    host.call('operator_set_shard_role', [{'some': {'realm': host.identity(world)}}])
    host.call('operator_set_shard_role', [{'some': {'world': host.identity()}}], database=world)
    host.wait_until(lambda: len(host.rows('SELECT world FROM game_character_names_ready')) == 1,
                    'World names did not arrive', timeout=20)

    def select(name):
        host.account(name.upper())
        client = admitted(host.connect(name.upper()))
        client.send(CHAR_CREATE, name.encode() + b'\0' + bytes([1, 1, 0, 0, 0, 0, 0, 0, 0]))
        assert client.read() == (0x3a, b'\x2e')
        guid = host.rows(f"SELECT guid FROM game_character WHERE name = '{name}'", world)[0][0]
        host.sql(f'UPDATE game_character SET x = 0, y = 0, z = 0 WHERE guid = {guid}', world)
        return guid, client

    guid, stayed = select('Stayed')
    stayed.send(LOGIN, struct.pack('<Q', guid))
    while guid not in creates([stayed.read()]):
        pass
    enter_at_once(host, stayed, [select(name) for name in crowd_names()])


def crowd_names():
    return [f'Crowd{chr(97 + index // 26)}{chr(97 + index % 26)}' for index in range(CROWD)]


def admitted(client):
    opcode, body = client.read()
    assert (opcode, body[:1]) == (0x1ee, b'\x0c'), (hex(opcode), body.hex())
    return client


def enter_at_once(host, stayed, crowd):
    """One client of the crowd leaves and one is refused. Neither holds up the rest."""
    host.account('REFUSED')
    refused = admitted(host.connect('REFUSED'))
    stayed.collect()
    left_guid, left = crowd.pop(CROWD // 2)
    started = time.monotonic()
    for guid, client in crowd[:CROWD // 2]:
        client.send(LOGIN, struct.pack('<Q', guid))
    left.send(LOGIN, struct.pack('<Q', left_guid))
    left.close()
    refused.send(LOGIN, struct.pack('<Q', 0xffffff))
    for guid, client in crowd[CROWD // 2:]:
        client.send(LOGIN, struct.pack('<Q', guid))

    missing = {guid for guid, _ in crowd}
    ahead, seconds = [], []
    while missing:
        pinged = time.monotonic()
        entered = missing.intersection(creates(stayed.collect()))
        seconds.append(time.monotonic() - pinged)
        ahead.append(len(entered))
        missing -= entered
        assert time.monotonic() - started < 20, f'{len(missing)} of {len(crowd)} Characters did not enter'
    result = (f'{len(crowd)} Characters entered in {time.monotonic() - started:.2f} s, {ahead[0]} of them before the '
              f'first PONG of the player who stayed; {len(ahead)} pings, the slowest in {max(seconds) * 1000:.0f} ms')
    # Without turns, the first ping waits behind the whole crowd. Its time does not show that, because a
    # PONG also waits for the disk. A pause of this client lets a few Characters enter before its ping.
    assert ahead[0] < CROWD // 2, result
    print(result, flush=True)
    for guid, client in crowd:
        assert guid in creates(client.collect()), guid
    assert any(opcode == LOGIN_FAILED for opcode, _ in refused.collect())


def check_silence(host):
    """A client that takes output but sends nothing is, to the Host, one whose link is gone. One that loads
    a far teleport is silent for as long and stays."""
    def settled(name):
        """A client whose answer to a far teleport has ended the longer limit of its login."""
        client = host.enter_world(name, at=(0, 5, 0, 0))
        for map_id, x in ((1, 20), (0, 5)):
            host.call('debug_teleport', [client.guid, map_id, x, 0, 0, 0])
            assert client.guid in creates(client.collect()), 'the far teleport did not finish'
        return client

    host.account('SELECTING')
    selecting = admitted(host.connect('SELECTING'))
    selecting.collect()
    mover = host.enter_world('Mover', at=(0, 0, 0, 0))
    idle = settled('Idle')
    loading = settled('Loading')
    host.call('debug_teleport', [loading.guid, 1, 20, 0, 0, 0])
    assert any(opcode == NEW_WORLD for opcode, _ in loading.collect(auto_ack=False))
    silent = settled('Silent')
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
