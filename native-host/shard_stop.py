"""Checks that a planned stop leaves on disk where each Character stood, with its health and power,
and that no Shard can keep the Host from ending in time."""

from contextlib import contextmanager, suppress
import os
import re
import shutil
import signal
import socket
import struct
import subprocess
import threading
import time

from headless import packed_guid
from realm_petition import insert
import stored_tables
import transfer_recovery

STOP = 'native_shard_stop'
LIMIT_SECONDS = 10
SHARD_LIMIT_SECONDS = 9.5
# How late a slow machine may see the end of the process. `lyracore stop` waits 15 seconds in all.
GRACE_SECONDS = 3
# The latest first save of a World Session: one and a half intervals of the periodic save.
FIRST_SAVE_SECONDS = 90
STATE = ('x', 'y', 'z', 'health', 'power')
KINDS = ('<f', '<f', '<f', '<I', '<I')
WOLF, BOAR = 51000, 51008
TAME_BEAST = 50300
CROWD = 500
# `FunctionBudget::DEFAULT_BUDGET` in SpacetimeDB.
FUEL = 120_000_000_000
PING = 0x1dc
ACTION_BAR, TEXT_EMOTE, SEEN_EMOTE, WAVE = 0x2bf, 0x104, 0x105, 101
# More requests than an Account may send at once, see native-host/src/limits.rs. The budget refills meanwhile.
FLOOD = 5_000
# Every three Characters of a map, once for each entity on it. For 500 Characters and one entity the writer
# needs a third of a second.
EVERY_THREE = ('SELECT COUNT(*) AS n FROM game_world_entity e JOIN game_character a ON e.map_id = a.map_id '
               'JOIN game_character b ON a.map_id = b.map_id JOIN game_character c ON b.map_id = c.map_id')
BUSY_SECONDS = 3
# The rounds of `debug::break_shard_start` for which a slow start lasts: 2 to 5 seconds, and half of the
# fuel. Another Shard whose Module the Host loads only after this one has to open in that time.
SLOW_START = 8_000_000_000


def check(host):
    host.call('native_set_world_settings', ['Welcome to LyraCore.', True, 1, False])
    shard = StoredShard(host)
    for number, signalled in enumerate((signal.SIGTERM, signal.SIGINT)):
        check_signal(host, shard, signalled, 300 * number)
    check_crowd(host, shard)
    check_signals_before_a_shard_is_open(host)
    hung = host.add_database(guid_base=1_000_000_000)
    check_packets_during_a_stop(host, shard, hung)
    check_stop_while_a_shard_opens(host, shard, hung)
    check_blocked_log(host, shard)
    # The runner would delete every Character that a check created, one call each.
    host.characters = host.character_guids()


def check_signal(host, shard, signalled, y):
    name = signalled.name.removeprefix('SIG').lower()
    fighter = host.enter_world(f'Fighter{name}', at=(0, 0, y, 0))
    runner = host.enter_world(f'Runner{name}', at=(0, 0, y + 100, 0))
    guids = (fighter.guid, runner.guid)
    for [due] in host.rows('SELECT next_save_micros FROM game_native_player'):
        assert due / 1_000_000 - time.time() < FIRST_SAVE_SECONDS, due
    fight(host, fighter.guid, fighter)
    with running(runner, y + 100):
        fighter.send(0xb7, struct.pack('<IIffffI', 0, 1000, 0.5, y, 0, 0, 0))
        host.wait_until(lambda: unit(host, fighter.guid)[0] == 0.5 and unit(host, runner.guid)[0] > 5,
                        'the Characters did not move')
        for guid in guids:
            assert stored(host, guid) != packed(unit(host, guid)), 'the last save already holds this state'
        health, reached = unit(host, fighter.guid)[3], unit(host, runner.guid)[0]
        elapsed = stop(host, signalled)
    assert host.process.returncode == 0 and elapsed < LIMIT_SECONDS, (host.process.returncode, elapsed)
    # The process that supervises native rules passes every signal on as SIGTERM.
    reported = signal.SIGTERM if host.native else signalled
    assert f'{reported.name}: stopping every Shard' in host.log_text()

    saved, after = shard.last_stop(host)
    assert set(guids) <= set(saved) and not after, (saved, after)
    fought, ran = (unpacked(saved[guid]) for guid in guids)
    assert fought[0] == 0.5 and fought[3] <= health and ran[0] > reached - 0.1, (fought, health, ran, reached)
    host.restart()
    for guid in guids:
        assert stored(host, guid) == saved[guid], guid
        assert host.rows(f'SELECT online FROM game_character WHERE guid = {guid}') == [[False]]


def check_crowd(host, shard):
    """Bodies without a World Session, which no logout saves after the restart."""
    before = host.character_guids()
    for number in range(CROWD):
        group, member = divmod(number, 10)
        if not member:
            account = host.account(f'BLITZ{group}')
        first, second = divmod(number, 26)
        host.call('create_character', [account.id, f'Blitz{chr(97 + first)}{chr(97 + second)}', 1, 1] + [0] * 6)
    crowd = host.character_guids() - before
    assert len(crowd) == CROWD, len(crowd)
    for guid in crowd:
        host.call('debug_spawn_player_entity', [guid])
    wounded = min(crowd)
    host.call('debug_set_health', [wounded, 7])
    tamer = host.character('Tamer', race=3, cls=3)
    host.call('debug_spawn_player_entity', [tamer])
    host.call('debug_set_level', [tamer, 20])
    host.call('debug_spawn_at_feet', [tamer, BOAR, 3])
    [[boar]] = host.rows(f'SELECT guid FROM game_world_entity WHERE entry = {BOAR}')
    host.call('debug_force_cast_at', [tamer, TAME_BEAST, boar])
    [[pet]] = host.rows(f'SELECT live_pet_guid FROM game_hunter_pet_protocol WHERE owner_guid = {tamer}')
    host.call('debug_set_health', [pet, 5])
    pet_health = f'SELECT saved_health FROM game_hunter_pet WHERE owner_guid = {tamer}'
    [[health_before]] = host.rows(pet_health)
    played = 'SELECT guid, played_total_secs, session_start_micros FROM game_character'
    clocks = {guid: clock for guid, *clock in host.rows(played) if guid in crowd}
    # Nothing moves or heals a body without a World Session, so this is also its state at the stop.
    units = {guid: packed(state) for guid, *state in
             host.rows(f'SELECT guid, {", ".join(STATE)} FROM game_world_entity WHERE entry = 0') if guid in crowd}
    elapsed = stop(host, signal.SIGTERM)
    assert host.process.returncode == 0 and elapsed < LIMIT_SECONDS, (host.process.returncode, elapsed)
    saved, after = shard.last_stop(host)
    assert len(units) == CROWD and units.items() <= saved.items() and not after, (len(units), len(saved), after)
    duration, fuel = re.findall(rf'`{STOP}` took (\S+) and (\d+) units of fuel', host.log_text())[-1]
    print(f'a stop with {len(saved)} Characters took {duration} and {int(fuel) / FUEL:.2%} of the fuel; '
          f'the process ended after {elapsed:.2f} s', flush=True)
    assert int(fuel) < FUEL / 10, fuel
    host.restart()
    assert struct.unpack('<I', stored(host, wounded)[3]) == (7,)
    [[health]] = host.rows(pet_health)
    assert 5 <= health < health_before, (health_before, health)
    assert {guid: clock for guid, *clock in host.rows(played) if guid in crowd} == clocks, 'nobody played'


def check_signals_before_a_shard_is_open(host):
    host.kill()
    for delay in (0, 0.05, 0.2, 1):
        host.start()
        time.sleep(delay)
        # The Host can miss a signal that arrives while it installs its handlers, so this sends more.
        for _ in range(2 * LIMIT_SECONDS):
            host.process.send_signal(signal.SIGTERM)
            with suppress(subprocess.TimeoutExpired):
                host.process.wait(timeout=1)
                break
        # Before the Host handles signals nothing is open, and the signal itself ends it.
        assert host.process.returncode in (0, -signal.SIGTERM), (delay, host.process.returncode)

    host.start()
    host.wait_until(host.answers, 'the Shard did not open')
    if host.native:
        return
    # Without its cache the Host compiles the Module again, so the Shard opens for many seconds.
    log = reopen(host, before_start=lambda: shutil.rmtree(host.data / 'cache'))
    elapsed = stop(host, signal.SIGINT)
    assert host.process.returncode == 0 and elapsed < LIMIT_SECONDS / 2, (host.process.returncode, elapsed)
    assert '`native_shard_start` took' not in log(), 'the Shard was open before the signal'
    # Requests wait for the Shard all the while, and must not make the Host report it as closed.
    host.restart()
    host.wait_until(lambda: 'accepts players' in log(), 'the game ports did not open')


def reopen(host, before_start=None):
    """Kills the Host and starts it again. Returns once it has begun to open the Shard, with a function
    that reads its log from this start on."""
    launch = f'launching module db={identity_of(host)}'
    host.kill()
    if before_start:
        before_start()
    logged = len(host.log_text())

    def log():
        return host.log_text()[logged:]
    host.start()
    host.wait_until(lambda: launch in log(), 'the Shard did not begin to open', interval=0.01)
    return log


def check_stop_while_a_shard_opens(host, shard, hung):
    """The hung Shard holds the Host for longer than the other one needs to open."""
    identity = identity_of(host)
    insert(host, None, 'game_package_config', {'id': 0, 'package_name': 'debug', 'key': 'ShardStart.Break',
        'value': str(SLOW_START)})
    host.wait_until(lambda: not host.rows('SELECT connection_id FROM game_native_player'), 'a Character is still logging out')
    log = reopen(host)
    host.wait_until(lambda: host.answers(hung), 'the hung Shard did not open')
    host.call('debug_break_shard_stop', [True], database=hung)
    logged = len(shard.reducers())
    assert '`native_shard_start` took' in log(), log()
    assert identity not in ''.join(re.findall('`native_shard_start` took.*', log())), 'the start was not slow'
    # The start ends in the middle of the stop.
    stop(host, signal.SIGTERM)
    assert f'failed to init replica {shard.directory.name} for {identity}: this host is stopping' in log(), log()
    assert set(shard.reducers()[logged:]) <= {'native_shard_start'}, 'the Shard ran during the stop'
    host.restart()


def check_packets_during_a_stop(host, shard, hung):
    """The Host itself relays movement, so an observer sees whether it still reads what a player sends."""
    runner = host.enter_world('Halted', at=(0, 0, 600, 0))
    observer = host.enter_world('Observer', at=(0, 10, 600, 0))

    def move(opcode, millis, x):
        runner.send(opcode, struct.pack('<IIffffI', 0, millis, x, 600, 0, 0, 0))
    move(0xee, 1000, 1)
    host.wait_until(lambda: any(opcode == 0xee and packed_guid(body) == runner.guid
        for opcode, body in observer.collect()), 'the observer did not see the movement')
    runner.collect()
    standing = packed(unit(host, runner.guid))

    host.call('debug_break_shard_stop', [True], database=hung)
    saves = len(saves_of(host))
    host.process.send_signal(signal.SIGTERM)
    host.wait_until(lambda: len(saves_of(host)) > saves, 'the Shard did not save')
    for client in (runner, observer):
        while client.readable(0.5):
            client.read()
    for step in range(5):
        move(0xee, 2000 + 100 * step, 5 + step)
    move(0xb7, 3000, 20)
    # A closed connection is readable too.
    assert not observer.readable(1) and not runner.readable(0), 'the Host read a packet or closed a connection'
    assert host.process.poll() is None, 'the hung Shard did not hold the Host'
    host.process.wait(timeout=2 * LIMIT_SECONDS)
    saved, after = shard.last_stop(host)
    assert saved[runner.guid] == standing and not after, (saved, standing, after)
    host.restart()
    assert stored(host, runner.guid) == standing


def check_blocked_log(host, shard):
    """Nobody reads the output of the Host, so its first log line of the stop never returns. Neither do the
    lines of two players who reach a limit, one on each thread that runs the world sockets, and a line of
    every worker that serves the other ports."""
    [[guid]] = host.rows("SELECT guid FROM game_character WHERE name = 'Blitzaa'")
    players = [host.enter_world(name, at=(0, 0, 900, 0)) for name in ('Loud', 'Louder', 'Quiet')]
    make_it_log(host, *players)
    lines = [f'Account {name} reached its request limit' for name in ('LOUD', 'LOUDER')]
    if host.native:
        lines += ['the writer of the World Shard can run', 'of a core and run on two threads']
    for line in lines:
        host.wait_until(lambda: line in host.log_text(), f'the Host did not log: {line}')
    [[full_health]] = host.rows(f'SELECT health FROM game_world_entity WHERE guid = {players[0].guid}')
    host.kill()
    log = host.log
    reader, writer = os.pipe()
    try:
        with os.fdopen(writer, 'w') as host.log:
            host.start()
            host.wait_until(host.answers, 'the Shard did not open')
            # A body without a World Session, which only the stop can save.
            host.call('debug_spawn_player_entity', [guid])
            host.call('debug_set_health', [guid, 9])
            # A second open file, because the flag of the first is the Host's too.
            filler = os.open(f'/proc/self/fd/{writer}', os.O_WRONLY | os.O_NONBLOCK)
            for size in (4096, 1):
                with suppress(BlockingIOError):
                    while True:
                        os.write(filler, bytes(size))
            os.close(filler)
            players = [host.log_in(player.guid) for player in players]
            host.call('debug_set_health', [players[0].guid, 9])
            make_it_log(host, *players)
            block_the_workers(host)
            check_saves_go_on(*players[1:])
            elapsed = stop(host, signal.SIGTERM)
    finally:
        host.log = log
        os.close(reader)
    assert host.process.returncode == 1, host.process.returncode
    assert LIMIT_SECONDS <= elapsed < LIMIT_SECONDS + GRACE_SECONDS, elapsed
    saved, after = shard.last_stop(host)
    assert saved[guid][3] == struct.pack('<I', 9) and not after, (saved[guid], after)
    # Its last save before the stop was at the login. Since then it can have healed a little.
    health = unpacked(saved[players[0].guid])[3]
    assert 9 <= health < full_health, (health, full_health)
    host.restart()
    for each in (guid, players[0].guid):
        assert stored(host, each) == saved[each], each


def make_it_log(host, first, second, quiet):
    """Two players send more than the Host takes at once, and a third one still gets an answer. In between the
    writer is busy for some seconds, which takes the world sockets away from it."""
    # The writer has the world sockets now, so the line about this limit comes from there.
    flood(first)

    def load():
        until = time.monotonic() + BUSY_SECONDS
        with suppress(OSError):
            while time.monotonic() < until:
                host.rows(EVERY_THREE)
    thread = threading.Thread(target=load, daemon=True)
    thread.start()
    # The Host does not answer if the writer waits for the log.
    thread.join(timeout=LIMIT_SECONDS)
    # The thread `world-sockets` keeps them for five calm seconds, so this line comes from there.
    flood(second)
    quiet.collect()


def block_the_workers(host):
    """Each broken logon connection makes the worker that serves it write a line."""
    for _ in range(4 * os.cpu_count()):
        with socket.create_connection((host.game_address, host.logon_port)) as connection:
            connection.sendall(b'\xff' * 40)
        time.sleep(0.02)
    try:
        host.request('/v1/ping', timeout=2)
    except OSError:
        return
    raise AssertionError('a worker of the Host does not wait for the log')


def check_saves_go_on(listener, speaker):
    """Each change of the action bar is saved, and nobody hears the emote before that is done."""
    for number in range(1, 6):
        speaker.send(ACTION_BAR, bytes([number]))
        speaker.send(TEXT_EMOTE, struct.pack('<IIQ', WAVE, number, 0))
        until = time.monotonic() + LIMIT_SECONDS
        heard = False
        while not heard and time.monotonic() < until:
            if listener.readable(0.1):
                opcode, body = listener.read()
                heard = opcode == SEEN_EMOTE and struct.unpack_from('<I', body, 12)[0] == number
        assert heard, f'the save {number} waits for the log'


def flood(player):
    for number in range(FLOOD):
        player.send(PING, struct.pack('<II', number, 0))
    time.sleep(1)


def check_split_realm(host):
    """One Shard hangs, so what the others do in the same stop has 10 seconds to go wrong."""
    host.call('native_set_world_settings', ['Welcome to LyraCore.', True, 1, False])
    eastern, kalimdor, client, guid = transfer_recovery.setup(host)
    # The first login on a World Shard plays the intro, and no creature fights a Character that watches it.
    client.send(0xfc)
    shard = StoredShard(host, eastern)

    wolf = fight(host, guid, client, eastern)
    host.call('debug_break_shard_stop', [True], database=kalimdor)
    host.process.send_signal(signal.SIGTERM)
    host.wait_until(lambda: saves_of(host, eastern), 'the World Shard did not save')
    assert host.process.poll() is None, 'the hung Shard did not hold the Host'
    stops = []
    host.restart(before_start=lambda: stops.append(shard.last_stop(host)))
    [(saved, after)] = stops
    assert guid in saved and not after, (saved, after)
    assert stored(host, guid, eastern) == saved[guid], 'a kill after the save lost it'

    client = host.connect('RECOVERY')
    assert client.read()[0] == 0x1ee
    transfer_recovery.enter(host, client, guid, eastern)
    host.call('debug_set_health', [wolf, 0], database=eastern)
    fight(host, guid, client, eastern)
    host.call('debug_break_shard_stop', [True], database=kalimdor)
    host.call('debug_break_shard_stop', [False])
    saves = len(saves_of(host, eastern))
    started = time.monotonic()
    host.process.send_signal(signal.SIGTERM)
    host.wait_until(lambda: len(saves_of(host, eastern)) > saves, 'the World Shard did not save')
    for port in (host.world_port, host.logon_port):
        host.wait_until(lambda: refuses(port), f'port {port} is open during the stop', timeout=GRACE_SECONDS)
    assert host.process.poll() is None, 'the ports closed only with the process'
    host.process.send_signal(signal.SIGTERM)
    host.process.send_signal(signal.SIGINT)
    host.process.wait(timeout=2 * LIMIT_SECONDS)
    elapsed = time.monotonic() - started
    assert host.process.returncode == 1 and unsaved(host), host.process.returncode
    assert SHARD_LIMIT_SECONDS <= elapsed < LIMIT_SECONDS + GRACE_SECONDS, elapsed
    log = host.log_text()
    for name, reason in ((kalimdor, 'it took longer than 9.5s'), (host.database, 'broken by debug_break_shard_stop')):
        assert re.search(rf'Shard {name} \(\w+\) did not stop, .*{reason}', log), name
    saved, after = shard.last_stop(host)
    assert guid in saved, saved
    # Its fight would have gone on for those 10 seconds.
    assert not after, f'the Shard ran on after its stop: {after}'
    host.restart()
    assert stored(host, guid, eastern) == saved[guid]


def stop(host, signalled):
    """Returns the seconds until the process ended."""
    assert unsaved(host), 'nothing would tell that this Host was killed'
    started = time.monotonic()
    host.process.send_signal(signalled)
    host.process.wait(timeout=2 * LIMIT_SECONDS)
    elapsed = time.monotonic() - started
    assert unsaved(host) == (host.process.returncode != 0), host.process.returncode
    return elapsed


def unsaved(host):
    """What `lyracore stop` reads once the process is gone."""
    return (host.data / 'unsaved').exists()


def refuses(port):
    try:
        socket.create_connection(('127.0.0.1', port), timeout=1).close()
    except ConnectionRefusedError:
        return True
    return False


def saves_of(host, database=None):
    """The log lines that report a Shard Stop of the database on disk."""
    return re.findall(rf'`{STOP}` took .* on {identity_of(host, database)}, and is on disk', host.log_text())


def identity_of(host, database=None):
    return host.identity(database)['__identity__'].removeprefix('0x')


def fight(host, guid, client, database=None):
    """Returns the guid of the creature, once the Character has lost health and gained rage."""
    query = f'SELECT guid FROM game_world_entity WHERE entry = {WOLF}'
    before = host.rows(query, database)
    vitals = f'SELECT health, power FROM game_world_entity WHERE guid = {guid}'
    [[start, _]] = host.rows(vitals, database)
    host.call('debug_spawn_at_feet', [guid, WOLF, 3], database=database)
    [[wolf]] = [row for row in host.rows(query, database) if row not in before]
    client.send(0x141, struct.pack('<Q', wolf))

    def fought():
        [[health, rage]] = host.rows(vitals, database)
        return 0 < health < start and rage
    host.wait_until(fought, 'the fight did not begin')
    return wolf


@contextmanager
def running(client, y):
    """The Character runs along x with a heartbeat every tenth of a second, until the Host is gone."""
    done = threading.Event()

    def run():
        step = 0
        with suppress(OSError):
            while not done.wait(0.1):
                step += 1
                client.send(0xee, struct.pack('<IIffffI', 1, 1000 + 100 * step, 0.7 * step, y, 0, 0, 0))
    thread = threading.Thread(target=run)
    thread.start()
    try:
        yield
    finally:
        done.set()
        thread.join()


def unit(host, guid):
    return host.rows(f'SELECT {", ".join(STATE)} FROM game_world_entity WHERE guid = {guid}')[0]


def stored(host, guid, database=None):
    return packed(host.rows(f'SELECT {", ".join(STATE)} FROM game_character WHERE guid = {guid}', database)[0])


def packed(state):
    """The bytes of each value as the database stores it, because SQL rounds a coordinate for print."""
    return tuple(struct.pack(kind, value) for kind, value in zip(KINDS, state))


def unpacked(state):
    return [struct.unpack(kind, value)[0] for kind, value in zip(KINDS, state)]


class StoredShard:
    """The commit log of one Shard, whose tables it looks up while the Host still answers."""

    def __init__(self, host, database=None):
        # The databases of the Host are in the order of their first publish, as the replicas are.
        replicas = sorted(host.data.glob('replicas/*'), key=lambda path: int(path.name))
        self.directory = replicas[[None, *host.databases].index(database)]
        self.layouts = stored_tables.row_layouts(host, database)
        self.characters = stored_tables.reader(host, 'game_character', database)
        self.checked = {}

    def transactions(self, rows=None):
        segments = sorted(self.directory.glob('clog/*.log'))
        return stored_tables.logged_transactions(segments, self.layouts, rows, self.checked)

    def reducers(self):
        return [reducer for reducer, _ in self.transactions() if reducer]

    def last_stop(self, host):
        """The state of each Character that the last Shard Stop in the log saved, and the reducers that
        the log holds after it."""
        characters, read = self.characters
        rows = {characters: set()}
        before, saved, after = set(), None, []
        for reducer, _ in self.transactions(rows):
            if reducer == STOP:
                saved, after = rows[characters] - before, []
            elif reducer:
                after.append(reducer)
            before = set(rows[characters])
        assert saved is not None, f'the log holds no {STOP}:\n{host.log_text()[-2000:]}'
        return {row['guid']: packed(row[name] for name in STATE) for row in map(read, saved)}, after
