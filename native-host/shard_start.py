"""Checks that the Host opens every Shard when it starts, lets players in once all of them have started,
and gets a Shard that cannot start going again with a publish."""

from concurrent.futures import ThreadPoolExecutor
import re
import signal
import socket
import time

from host import SETTLE_SECONDS
from realm_petition import insert
from shard_stop import FUEL, SLOW_START, identity_of, reopen, stop

MEASURED = re.compile(
    r'`native_shard_start` took \S+ \(\S+ with its commit\) and (\d+) of (\d+) units of fuel on (\w+); '
    r'Wasm memory: (\d+) bytes before, (\d+) after; resident memory of the process: '
    r'(\d+) kB \(peak (\d+) kB\) before, (\d+) kB \(peak (\d+) kB\) after; ')
ACCEPTS = re.compile(r'the (World|Logon) port \S+ accepts players')
# `debug::break_shard_start` in the Module reads this row.
SETTING = 'ShardStart.Break'
BROKEN = f'broken by {SETTING}'


def check(host):
    host.call('native_set_world_settings', ['Welcome to LyraCore.', True, 1, False])
    character = host.character('Waiting')
    other = host.add_database(guid_base=1_000_000_000)
    for database in (None, other):
        insert(host, database, 'game_package_config', {'id': 0, 'package_name': 'debug', 'key': SETTING, 'value': '0'})
    check_player_who_comes_early(host, other)
    check_failed_start(host, other)
    host.log_in(character)


def check_player_who_comes_early(host, other):
    break_start(host, SLOW_START)
    log = reopen(host)
    with socket.create_connection(('127.0.0.1', host.world_port), timeout=SETTLE_SECONDS) as player:
        assert not ACCEPTS.search(log()), 'the game ports accepted players before every Shard had started'
        assert player.recv(4), 'the Host closed the connection of an early player'
        assert len(ACCEPTS.findall(log())) == 2, 'the Host served a player before every Shard had started'
    lines = log()
    starts = list(MEASURED.finditer(lines))
    assert [start[3] for start in starts] == [identity_of(host, other), identity_of(host)], (
        f'one Shard waited for the other: {lines}')
    for start in starts:
        fuel, budget, _, wasm_before, wasm_after, resident, peak, resident_after, peak_after = start.groups()
        # Native rules use no fuel and no WASM memory.
        assert int(budget) == FUEL and (int(fuel) == 0 if host.native else 0 < int(fuel) < FUEL), start[0]
        assert host.native or 0 < int(wasm_before) <= int(wasm_after), start[0]
        assert 0 < int(resident) <= int(peak) <= int(peak_after) and int(resident_after) <= int(peak_after), start[0]
    assert sorted(port for port in ACCEPTS.findall(lines)) == ['Logon', 'World'], lines
    assert ACCEPTS.search(lines).start() > starts[-1].start(), lines
    break_start(host, 0)


def check_failed_start(host, other):
    """Breaks the Shard that no player connects to first, because the one they connect to is healthy then."""
    break_start(host, 'fail', database=other)
    log = reopen(host)
    wait_until_refused(host, log, other)
    host.wait_until(host.answers, 'the healthy Shard is closed too')
    # Its log is there to be read. Nothing runs on the Shard, and no request starts it again.
    host.request('/v1/ping')
    assert BROKEN in host.request(f'/v1/database/{other}/logs?num_lines=100').decode()
    for attempt in (lambda: host.call('debug_rearm_creature_tick', [1000], database=other),
                    lambda: host.sql('SELECT id FROM game_account', other)):
        reason = refuses(attempt)
        assert 'no such module' in reason, reason
    assert log().count('`native_shard_start` failed on') == 1, log()

    # The new Module fails in the same way, so the Shard stays closed and the next publish still works.
    module = host.module.read_bytes()
    assert BROKEN in refuses(lambda: host.publish(module, other))
    assert not lets_in(host)[0]
    module = module.replace(SETTING.encode(), SETTING[::-1].encode())
    host.publish(module, other)
    assert host.answers(other), 'the publish did not open the Shard'
    assert lets_in(host)[0], 'the game ports refuse players after the publish'
    # That publishes the Module which reads the setting, so the next start would fail.
    break_start(host, 0, database=other)
    check_player_during_a_publish(host, other)

    # A Shard that did not start has nothing to save.
    break_start(host, 'fail')
    log = reopen(host)
    wait_until_refused(host, log, host.database)
    elapsed = stop(host, signal.SIGTERM)
    assert host.process.returncode == 0 and elapsed < 5, (host.process.returncode, elapsed, log())
    host.start()
    host.wait_until(lambda: host.answers(other), 'the healthy Shard is closed too')
    host.publish(module)
    assert lets_in(host)[0], 'the game ports refuse players after the publish'


def wait_until_refused(host, log, closed):
    host.wait_until(lambda: re.search(rf'the game ports refuse every player .*: {closed} \(', log()),
                    'the start did not fail')
    assert BROKEN in log() and 'until a publish replaces its module' in log(), log()
    greeted, waited = lets_in(host)
    assert not greeted and waited < 1, f'the Host kept a player waiting for {waited:.1f} s whom it cannot admit'
    assert not ACCEPTS.search(log()), log()


def check_player_during_a_publish(host, shard):
    """The Host compiles a Module that it has not seen while it holds the Shard, which takes some seconds."""
    module = host.variant(b'shard-start')
    with ThreadPoolExecutor(max_workers=1) as publisher:
        publish = publisher.submit(host.publish, module, shard)
        players = []
        while not publish.done():
            players.append(lets_in(host))
        publish.result()
    # The Host gives up after 5 seconds, so a slow publish can still turn a player away.
    assert all(greeted or waited > 4 for greeted, waited in players), players
    # Native rules open in a few milliseconds, which a player can miss.
    assert host.native or max(waited for _, waited in players) > 0.2, f'no player met the publish: {players}'
    assert lets_in(host)[0], 'the game ports refuse players after the publish'


def lets_in(host):
    """Whether the World port greets a new player, and after how many seconds it does or closes the connection."""
    with socket.create_connection(('127.0.0.1', host.world_port), timeout=SETTLE_SECONDS) as player:
        started = time.monotonic()
        return bool(player.recv(4)), time.monotonic() - started


def break_start(host, value, database=None):
    """`value` is the number of rounds for which the start lasts. The start fails with any other value."""
    host.sql(f"UPDATE game_package_config SET value = '{value}' WHERE package_name = 'debug'", database)


def refuses(attempt):
    """Returns the reason."""
    try:
        attempt()
    except RuntimeError as error:
        return str(error)
    raise AssertionError('the Host accepted what it should refuse')
