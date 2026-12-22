"""Checks that the Host opens every Shard when it starts, lets players in once all of them have started,
and gets a Shard that cannot start going again with a publish."""

import re
import signal
import socket
import time

from host import SETTLE_SECONDS
from realm_petition import insert
from shard_stop import FUEL, reopen, stop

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
    insert(host, None, 'game_package_config', {'id': 0, 'package_name': 'debug', 'key': SETTING, 'value': '0'})
    character = host.character('Waiting')
    other = host.add_database(guid_base=1_000_000_000)
    check_player_who_comes_early(host, other)
    check_failed_start(host, other)
    host.log_in(character)


def check_player_who_comes_early(host, other):
    until = time.time() + 8
    break_start(host, int(until * 1_000_000))
    log = reopen(host)
    host.wait_until(lambda: host.answers(other), 'one Shard waited for the other')
    with socket.create_connection(('127.0.0.1', host.world_port), timeout=SETTLE_SECONDS) as player:
        assert not ACCEPTS.search(log()), 'the game ports accepted players before every Shard had started'
        assert player.recv(4), 'the Host closed the connection of an early player'
        assert time.time() > until, 'the Host served a player before every Shard had started'
    lines = log()
    starts = list(MEASURED.finditer(lines))
    assert len(starts) == 2 and len({start[3] for start in starts}) == 2, lines
    for start in starts:
        fuel, budget, _, wasm_before, wasm_after, resident, peak, resident_after, peak_after = start.groups()
        assert 0 < int(fuel) < int(budget) == FUEL, start[0]
        assert 0 < int(wasm_before) <= int(wasm_after), start[0]
        assert 0 < int(resident) <= int(peak) <= int(peak_after) and int(resident_after) <= int(peak_after), start[0]
    assert sorted(port for port in ACCEPTS.findall(lines)) == ['Logon', 'World'], lines
    assert ACCEPTS.search(lines).start() > starts[-1].start(), lines


def check_failed_start(host, other):
    break_start(host, 'fail')
    log = reopen(host)
    closed = f'Shard {host.database} ('
    host.wait_until(lambda: closed in log(), 'the start did not fail')
    assert BROKEN in log() and 'until a publish replaces its module' in log(), log()
    ports = (host.world_port, host.logon_port)
    host.wait_until(lambda: not any(host.listens(port) for port in ports), 'a game port is open')
    # The data is there to be read. Nothing runs on the Shard, and no request starts it again.
    assert host.rows(f"SELECT value FROM game_package_config WHERE key = '{SETTING}'") == [['fail']]
    for _ in range(3):
        refuses(lambda: host.call('debug_create_fixture_instance', [1]))
    assert log().count(BROKEN) == 1, log()
    host.wait_until(lambda: host.answers(other), 'the other Shard is closed too')

    # The new Module fails in the same way, so the Shard stays closed and the next publish still works.
    module = host.module.read_bytes()
    assert BROKEN in refuses(lambda: host.publish(module))
    assert not any(host.listens(port) for port in ports)
    module = module.replace(SETTING.encode(), SETTING[::-1].encode())
    host.publish(module)
    host.wait_until(lambda: all(host.listens(port) for port in ports), 'the game ports stayed closed after the publish')
    assert host.answers(), 'the publish did not open the Shard'

    # A Shard that did not start has nothing to save.
    break_start(host, 'fail', key=SETTING[::-1])
    log = reopen(host)
    host.wait_until(lambda: closed in log(), 'the start did not fail')
    elapsed = stop(host, signal.SIGTERM)
    assert host.process.returncode == 0 and elapsed < 5, (host.process.returncode, elapsed, log())
    host.start()
    host.wait_until(lambda: host.answers(other), 'the other Shard is closed too')
    host.publish(host.module.read_bytes())
    host.wait_until(lambda: all(host.listens(port) for port in ports), 'the game ports stayed closed after the publish')


def break_start(host, value, key=SETTING):
    """`value` is a time in microseconds until which the start hangs. The start fails with any other."""
    host.sql(f"UPDATE game_package_config SET key = '{key}', value = '{value}' WHERE package_name = 'debug'")


def refuses(attempt):
    """Returns the reason."""
    try:
        attempt()
    except RuntimeError as error:
        return str(error)
    raise AssertionError('the Host accepted what it should refuse')
