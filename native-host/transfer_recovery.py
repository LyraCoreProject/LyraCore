"""A Transfer whose directory move the Realm Shard refuses, whose result is lost, or whose Import is
lost settles with one copy of its Character, for a World Session and for a Package Character."""

import struct
import time

from headless import creates
from package_groups import package_character

ORIGIN_MAP, DESTINATION_MAP = 0, 1


def setup(host):
    eastern = host.add_database(guid_base=1_000_000_000)
    kalimdor = host.add_database(guid_base=2_000_000_000)
    for shard in (eastern, kalimdor):
        host.call('debug_seed_scenario_fixtures', database=shard)
        host.call('operator_add_peer_shard', [host.identity(shard), shard])
        host.call('operator_add_peer_shard', [host.identity(), 'realm'], database=shard)
        host.sql('DELETE FROM game_character WHERE guid = 1', shard)
    host.call('operator_set_shard_role', [{'some': {'realm': host.identity(eastern)}}])
    for shard in (eastern, kalimdor):
        host.call('operator_set_shard_role', [{'some': {'world': host.identity()}}], database=shard)
    host.call('operator_add_peer_shard', [host.identity(kalimdor), 'kalimdor'], database=eastern)
    host.call('operator_add_peer_shard', [host.identity(eastern), 'eastern'], database=kalimdor)
    for map_id, shard in ((ORIGIN_MAP, eastern), (DESTINATION_MAP, kalimdor)):
        for owner in (None, eastern, kalimdor):
            host.call('operator_set_map_owner', [map_id, host.identity(shard)], database=owner)
    host.call('operator_set_character_start_map', [1, 1, ORIGIN_MAP])
    host.wait_until(lambda: len(host.rows('SELECT world FROM game_character_names_ready')) == 2, 'World names did not arrive')
    host.account('RECOVERY')
    client = host.connect('RECOVERY')
    assert client.read()[0] == 0x1ee
    client.send(0x36, b'Mover\0' + bytes([1, 1, 0, 0, 0, 0, 0, 0, 0]))
    assert client.read() == (0x3a, bytes([0x2e]))
    guid = host.rows("SELECT guid FROM game_character WHERE name = 'Mover'", eastern)[0][0]
    host.sql(f'UPDATE game_character SET x = 0, y = 0, z = 0 WHERE guid = {guid}', eastern)
    enter(host, client, guid, eastern)
    return eastern, kalimdor, client, guid


def enter(host, client, guid, shard):
    client.send(0x3d, struct.pack('<Q', guid))
    entered = []
    while guid not in creates(entered):
        entered.append(client.read())
    host.wait_until(lambda: host.rows('SELECT character_guid FROM game_native_player', shard) == [[guid]],
                    'the World Shard did not take the Character')
    client.collect()


def copies(host, shards, guid):
    """Per World Shard: whether it holds the Character row and whether a source or arrival fence
    holds it; and the World Shard the Realm directory names."""
    held = {}
    for shard in shards:
        row = bool(host.rows(f'SELECT guid FROM game_character WHERE guid = {guid}', shard))
        fenced = bool(host.rows(f'SELECT transfer_id FROM game_transfer_out WHERE character_guid = {guid}', shard)
                      or host.rows(f'SELECT transfer_id FROM game_transfer_in WHERE character_guid = {guid}', shard))
        held[shard] = (row, fenced)
    world = host.rows(f'SELECT world FROM game_character_directory WHERE guid = {guid}')
    owner = next((shard for shard in shards
                  if world and int(world[0][0][0], 16) == int(host.identity(shard)['__identity__'], 16)), None)
    return held, owner


def violation(held):
    """What breaks the Transfer invariant: an unfenced copy beside any other copy, which could be
    released into a second live Character, or no copy at all. No state of the saga allows either."""
    copies_held = [shard for shard, (row, _) in held.items() if row]
    live = [shard for shard, (row, fenced) in held.items() if row and not fenced]
    if not copies_held:
        return 'no copy'
    if live and len(copies_held) > 1:
        return 'an unfenced copy beside another copy'
    return None


def one_copy(host, shards, guid):
    """Fails when two looks in a row break the invariant: one look reads the Shards one after another,
    so a transaction between its reads can show a state no Shard was in; returns the second look."""
    seen = copies(host, shards, guid)
    if violation(seen[0]):
        again = copies(host, shards, guid)
        assert not violation(again[0]), f'{violation(again[0])} of {guid}: {seen} then {again}'
        seen = again
    return seen


def watch(host, shards, guid, condition, message, timeout=60):
    """Waits for `condition`, checking the invariant at every look."""
    deadline = time.monotonic() + timeout
    while True:
        seen = one_copy(host, shards, guid)
        if condition(*seen):
            return seen
        if time.monotonic() > deadline:
            raise AssertionError(f'{message}: {seen}')
        time.sleep(0.02)


def teleport(host, client, guid, source, map_id):
    host.call('debug_teleport', [guid, map_id, 20, 0, 0, 0], database=source)
    client.collect(auto_ack=False)
    client.send(0xdc)


def arrived(host, client, guid, target):
    entered = []
    while guid not in creates(entered):
        entered.append(client.read())
    host.wait_until(lambda: host.rows('SELECT character_guid FROM game_native_player', target) == [[guid]],
                    'the target did not adopt the Character')
    client.collect()


def fault(host, shard, name, on=True):
    host.call('debug_set_transfer_fault', [{name: []}, on], database=shard)


def check(host):
    eastern, kalimdor, client, guid = setup(host)
    shards = (eastern, kalimdor)

    # The Realm Shard refuses the directory move while it does not list the target; the source
    # resends it, and the Character waits fenced on the target while the directory names the source.
    host.call('operator_remove_peer_shard', [host.identity(kalimdor)])
    teleport(host, client, guid, eastern, DESTINATION_MAP)
    watch(host, shards, guid, lambda held, owner: held[kalimdor] == (True, True) and held[eastern] == (False, False)
          and owner == eastern, 'the import did not commit before the refused move')
    stop = time.monotonic() + 3
    while time.monotonic() < stop:
        held, owner = one_copy(host, shards, guid)
        assert held[kalimdor] == (True, True) and owner == eastern, held
        time.sleep(0.02)
    # The second resend falls due at the end of this loop, and its row is gone until the refusal returns.
    host.wait_until(lambda: resending(host, eastern, 13), 'the refused move was not kept')
    host.call('operator_add_peer_shard', [host.identity(kalimdor), 'kalimdor'])
    watch(host, shards, guid, lambda held, owner: held[kalimdor] == (True, False) and owner == kalimdor,
          'the resent move never settled', timeout=60)
    arrived(host, client, guid, kalimdor)

    # The source's result reducer loses the Import's result: the source keeps its fence, the
    # target its fenced arrival. Asking the target finds the arrival and rolls the Transfer forward.
    fault(host, kalimdor, 'loseResult')
    teleport(host, client, guid, kalimdor, ORIGIN_MAP)
    watch(host, shards, guid, lambda held, owner: held[eastern] == (True, True) and held[kalimdor] == (True, True)
          and not host.rows('SELECT id FROM game_peer_call WHERE kind = 13', kalimdor), 'the lost result left no stuck Transfer')
    fault(host, kalimdor, 'loseResult', False)
    transfer = host.rows('SELECT transfer_id FROM game_transfer_out', kalimdor)[0][0]
    host.call('operator_resolve_transfer', [transfer], database=kalimdor)
    watch(host, shards, guid, lambda held, owner: held[eastern] == (True, False) and held[kalimdor] == (False, False)
          and owner == eastern, 'the held Transfer did not roll forward')
    arrived(host, client, guid, eastern)
    assert not host.rows('SELECT transfer_id FROM game_transfer_refusal', eastern)
    assert not host.rows('SELECT transfer_id FROM game_transfer_departure', kalimdor)
    # The move carried the revision the Import did, which the target observed, so the target's own
    # later directory changes for the Character stay newer than the Realm Shard's.
    stored = host.rows(f'SELECT revision FROM game_character_directory_version WHERE guid = {guid}')[0][0]
    assert host.rows('SELECT revision FROM game_directory_clock', eastern)[0][0] >= stored

    # A held Transfer whose World Session closed while it was stuck releases the Character resident
    # and offline on its target, which reports the World Session closed; the next login enters there.
    fault(host, eastern, 'loseResult')
    teleport(host, client, guid, eastern, DESTINATION_MAP)
    watch(host, shards, guid, lambda held, owner: held[eastern] == (True, True) and held[kalimdor] == (True, True),
          'the lost result left no stuck Transfer')
    fault(host, eastern, 'loseResult', False)
    client.close()
    host.wait_until(lambda: not host.rows('SELECT connection_id FROM game_native_world_connection', eastern),
                    'the source kept the closed connection')
    transfer = host.rows('SELECT transfer_id FROM game_transfer_out', eastern)[0][0]
    host.call('operator_resolve_transfer', [transfer], database=eastern)
    watch(host, shards, guid, lambda held, owner: held[kalimdor] == (True, False) and held[eastern] == (False, False)
          and owner == kalimdor and not host.rows('SELECT connection_id FROM game_native_handoff', kalimdor)
          and not host.rows('SELECT account_id FROM game_native_away'),
          'the held Transfer of a closed World Session did not settle on its target')
    assert host.rows(f'SELECT online FROM game_character WHERE guid = {guid}', kalimdor) == [[False]]
    client = host.connect('RECOVERY')
    assert client.read()[0] == 0x1ee
    enter(host, client, guid, kalimdor)
    teleport(host, client, guid, kalimdor, ORIGIN_MAP)
    arrived(host, client, guid, eastern)

    # The source loses the Import before its target runs it. Asking the target finds nothing and
    # marks the Transfer refused there; the source then turns the Character back.
    origin = host.rows(f'SELECT map_id, x FROM game_character WHERE guid = {guid}', eastern)
    fault(host, eastern, 'loseImport')
    teleport(host, client, guid, eastern, DESTINATION_MAP)
    watch(host, shards, guid, lambda held, owner: held[eastern] == (True, True) and held[kalimdor] == (False, False),
          'the lost Import left no source fence')
    fault(host, eastern, 'loseImport', False)
    transfer = host.rows('SELECT transfer_id FROM game_transfer_out', eastern)[0][0]
    host.call('operator_resolve_transfer', [transfer], database=eastern)
    client.read_until_closed()
    watch(host, shards, guid, lambda held, owner: held[eastern] == (True, False) and held[kalimdor] == (False, False)
          and owner == eastern, 'the never-imported Transfer did not turn back')
    assert host.rows('SELECT transfer_id FROM game_transfer_refusal', kalimdor) == [[transfer]]
    assert host.rows(f'SELECT map_id, x FROM game_character WHERE guid = {guid}', eastern) == origin
    assert not host.rows('SELECT transfer_id FROM game_transfer_departure', eastern)
    try:
        host.call('operator_resolve_transfer', [transfer], database=eastern)
        raise AssertionError('a settled Transfer was resolved again')
    except RuntimeError as error:
        assert 'no cross-Shard source fence' in str(error), error
    client = host.connect('RECOVERY')
    assert client.read()[0] == 0x1ee
    enter(host, client, guid, eastern)
    one_copy(host, shards, guid)
    client = check_versions(host, eastern, kalimdor, client, guid)

    porter = check_package(host, eastern, kalimdor)
    check_loot_money(host, eastern, kalimdor, porter)


def check_versions(host, eastern, kalimdor, client, guid):
    """A World Session Transfer across Shards on two Module versions, in each direction."""
    shards = (eastern, kalimdor)

    # A target whose Module does not know kind 13 answers the Import Undelivered. A player waits and
    # nothing committed there, so the source turns the Character back and closes its World Session.
    origin = host.rows(f'SELECT map_id, x FROM game_character WHERE guid = {guid}', eastern)
    host.call('debug_set_unknown_peer_call_kind', [13, True], database=kalimdor)
    teleport(host, client, guid, eastern, DESTINATION_MAP)
    client.read_until_closed()
    watch(host, shards, guid, lambda held, owner: held[eastern] == (True, False) and held[kalimdor] == (False, False)
          and owner == eastern, 'the undelivered Import did not turn back')
    host.call('debug_set_unknown_peer_call_kind', [13, False], database=kalimdor)
    assert host.rows(f'SELECT map_id, x FROM game_character WHERE guid = {guid}', eastern) == origin
    assert not resending(host, eastern, 13), 'an undelivered World Session Import resends'
    settled(host, shards)
    client = host.connect('RECOVERY')
    assert client.read()[0] == 0x1ee
    enter(host, client, guid, eastern)

    # A Realm Shard whose Module does not know kind 13 answers the Moved Undelivered: it resends
    # until the Realm Shard runs it, while the target holds the Character behind its arrival fence.
    # The Handoff has no deadline before its Release, so it outlasts the 30 s adoption window.
    host.call('debug_set_unknown_peer_call_kind', [13, True])
    teleport(host, client, guid, eastern, DESTINATION_MAP)
    watch(host, shards, guid, lambda held, owner: held[kalimdor] == (True, True) and held[eastern] == (False, False)
          and owner == eastern and resending(host, eastern, 13), 'the undelivered Moved did not resend')
    stop = time.monotonic() + 31
    while time.monotonic() < stop:
        one_copy(host, shards, guid)
        time.sleep(0.5)
    assert host.rows('SELECT connection_id FROM game_native_handoff', kalimdor), 'the fenced Handoff expired'
    host.call('debug_set_unknown_peer_call_kind', [13, False])
    # After 31 s of resends the channel's backoff has reached its 30 s ceiling.
    watch(host, shards, guid, lambda held, owner: held[kalimdor] == (True, False) and owner == kalimdor,
          'the Moved did not land once the Realm Shard knew kind 13', timeout=60)
    arrived(host, client, guid, kalimdor)
    settled(host, shards)

    # A crossing begun on game_native_transfer before the publish finishes after it: the target's
    # old receiver imports it, and the source sends its Moved and Release on kind 13, which this
    # target answers only once it knows kind 13 again.
    fault(host, kalimdor, 'legacyNativeOutbox')
    host.call('debug_set_unknown_peer_call_kind', [13, True], database=eastern)
    teleport(host, client, guid, kalimdor, ORIGIN_MAP)
    watch(host, shards, guid, lambda held, owner: held[eastern] == (True, True) and held[kalimdor] == (False, False)
          and owner == eastern and resending(host, kalimdor, 13), 'the kind 13 Release did not wait')
    fault(host, kalimdor, 'legacyNativeOutbox', False)
    host.call('debug_set_unknown_peer_call_kind', [13, False], database=eastern)
    arrived(host, client, guid, eastern)
    assert not host.rows('SELECT id FROM game_native_transfer', kalimdor)
    settled(host, shards)

    # A move from before kind 13 that waits in game_native_transfer_moved_retry, with its Account
    # and revision, resends on kind 13 and the Realm Shard applies it.
    fault(host, eastern, 'legacyNativeMovedRetry')
    teleport(host, client, guid, eastern, DESTINATION_MAP)
    watch(host, shards, guid, lambda held, owner: held[kalimdor] == (True, True) and owner == eastern
          and host.rows('SELECT scheduled_id FROM game_native_transfer_moved_retry', eastern),
          'the move did not wait in the old retry table')
    fault(host, eastern, 'legacyNativeMovedRetry', False)
    arrived(host, client, guid, kalimdor)
    settled(host, shards)
    return client


def relocation(host, shard, id):
    rows = host.rows(f'SELECT result FROM game_package_relocation WHERE id = {id}', shard)
    return rows[0][0][0] if rows else None


def resending(host, shard, kind):
    """The calls of `kind` waiting to resend on `shard`."""
    return [row for row in host.rows('SELECT call FROM game_peer_call_retry', shard) if row[0][2] == kind]


def settled(host, shards):
    """No departure, no arrival, no Handoff, no pending departure and no Transfer call of kind 3 or
    13, or in the World Session Transfer tables from before kind 13, is left on any Shard."""
    def left():
        return [(shard, table) for shard in (*shards, None) for table, query in (
            ('departure', 'SELECT transfer_id FROM game_transfer_departure'),
            ('arrival', 'SELECT id FROM game_package_arrival'),
            ('call', 'SELECT id FROM game_peer_call WHERE kind = 3 OR kind = 13'),
            ('handoff', 'SELECT connection_id FROM game_native_handoff'),
            ('pending', 'SELECT connection_id FROM game_native_transfer_pending'),
            ('old import', 'SELECT id FROM game_native_transfer'),
            ('old move', 'SELECT id FROM game_native_transfer_moved'),
            ('old release', 'SELECT id FROM game_native_transfer_release'),
            ('old move retry', 'SELECT scheduled_id FROM game_native_transfer_moved_retry'),
            ('old release retry', 'SELECT scheduled_id FROM game_native_transfer_release_retry'),
        ) if host.rows(query, shard)] + [(shard, 'resend') for shard in (*shards, None)
                                           if resending(host, shard, 3) or resending(host, shard, 13)]
    host.wait_until(lambda: not left(), f'a settled relocation left {left()}')


def refusal(host, shard, id):
    rows = host.rows(f'SELECT result FROM game_package_relocation WHERE id = {id}', shard)
    return rows[0][0][1] if rows and rows[0][0][0] == 2 else None


def relocate(host, shard, guid, trigger):
    host.call('debug_request_package_relocation', ['test_fixture', guid, trigger], database=shard)
    return host.rows(f'SELECT id FROM game_package_relocation WHERE guid = {guid}', shard)[-1][0]


def check_package(host, eastern, kalimdor):
    """A Package relocation that "held" rolls forward with the crossing its Import carried, so the
    target accepts its Release; one that "never" ran turns back."""
    shards = (eastern, kalimdor)
    forward, backward = 5090670, 5090671
    for world in shards:
        for trigger, origin, target in ((forward, ORIGIN_MAP, DESTINATION_MAP), (backward, DESTINATION_MAP, ORIGIN_MAP)):
            host.sql(f'INSERT INTO game_area_trigger (id,map_id,x,y,z,radius,box_length,box_width,box_height,box_yaw) '
                     f'VALUES ({trigger},{origin},0,0,0,5,0,0,0,0)', world)
            host.sql(f"INSERT INTO game_areatrigger_teleport (trigger_id,target_map,x,y,z,o,name) "
                     f"VALUES ({trigger},{target},0,0,0,0,'Recovery')", world)
    guid = package_character(host, eastern, 'Porter', 'test_fixture')

    fault(host, eastern, 'loseResult')
    held = relocate(host, eastern, guid, forward)
    watch(host, shards, guid, lambda held_, owner: held_[eastern] == (True, True) and held_[kalimdor] == (True, True),
          'the lost relocation result left no stuck Transfer')
    fault(host, eastern, 'loseResult', False)
    host.call('operator_resolve_transfer', [held], database=eastern)
    watch(host, shards, guid, lambda held_, owner: held_[kalimdor] == (True, False) and held_[eastern] == (False, False)
          and owner == kalimdor and relocation(host, eastern, held) == 1,
          'the held relocation did not arrive')
    assert host.rows(f'SELECT guid FROM game_world_entity WHERE guid = {guid}', kalimdor) == [[guid]]
    assert not host.rows(f'SELECT id FROM game_package_arrival WHERE id = {held}', kalimdor)
    assert not host.rows('SELECT id FROM game_peer_call_retry', eastern), 'a leg of the held relocation kept resending'
    host.call('debug_take_package_relocation', ['test_fixture', held], database=eastern)
    settled(host, shards)

    fault(host, kalimdor, 'loseImport')
    never = relocate(host, kalimdor, guid, backward)
    watch(host, shards, guid, lambda held_, owner: held_[kalimdor] == (True, True) and held_[eastern] == (False, False),
          'the lost relocation Import left no source fence')
    fault(host, kalimdor, 'loseImport', False)
    host.call('operator_resolve_transfer', [never], database=kalimdor)
    watch(host, shards, guid, lambda held_, owner: held_[kalimdor] == (True, False) and held_[eastern] == (False, False)
          and owner == kalimdor and relocation(host, kalimdor, never) == 2,
          'the never-imported relocation did not turn back')
    assert host.rows(f'SELECT guid FROM game_world_entity WHERE guid = {guid}', kalimdor) == [[guid]]
    assert host.rows('SELECT transfer_id FROM game_transfer_refusal', eastern) == [[never]]
    assert not host.rows('SELECT transfer_id FROM game_transfer_departure', kalimdor)
    host.call('debug_take_package_relocation', ['test_fixture', never], database=kalimdor)
    settled(host, shards)

    def arrives(source, target, id):
        watch(host, shards, guid, lambda held_, owner: held_[target] == (True, False) and held_[source] == (False, False)
              and owner == target and relocation(host, source, id) == 1, f'relocation {id} did not arrive')
        host.call('debug_take_package_relocation', ['test_fixture', id], database=source)
        settled(host, shards)

    def stuck(source, target):
        watch(host, shards, guid, lambda held_, owner: held_[source] == (True, True) and held_[target] == (True, True),
              'the lost result left no stuck relocation')

    # A target on a Module without kind 13 answers it as Undelivered; the Import resends until the
    # target runs it, and the Character waits behind its source fence meanwhile.
    host.call('debug_set_unknown_peer_call_kind', [13, True], database=eastern)
    waiting = relocate(host, kalimdor, guid, backward)
    watch(host, shards, guid, lambda held_, owner: held_[kalimdor] == (True, True) and held_[eastern] == (False, False)
          and resending(host, kalimdor, 13), 'the unknown kind did not resend')
    host.call('debug_set_unknown_peer_call_kind', [13, False], database=eastern)
    arrives(kalimdor, eastern, waiting)

    # A crossing begun on kind 3 before the publish finishes after it: its Import lands as kind 3 and
    # the source sends its Moved and Release as kind 13, which the target's stored arrival accepts.
    fault(host, eastern, 'legacyKind3')
    host.call('debug_set_peer_call_outage', [True], database=kalimdor)
    legacy = relocate(host, eastern, guid, forward)
    watch(host, shards, guid, lambda held_, owner: held_[eastern] == (True, True)
          and resending(host, eastern, 3), 'the kind 3 Import did not wait')
    assert not resending(host, eastern, 13), 'the kind 3 crossing sent kind 13'
    fault(host, eastern, 'legacyKind3', False)
    host.call('debug_set_peer_call_outage', [False], database=kalimdor)
    arrives(eastern, kalimdor, legacy)

    # A kind 3 crossing whose result was lost before the publish resolves after it.
    fault(host, kalimdor, 'legacyKind3')
    fault(host, kalimdor, 'loseResult')
    host.call('debug_set_peer_call_outage', [True], database=eastern)
    held_legacy = relocate(host, kalimdor, guid, backward)
    watch(host, shards, guid, lambda held_, owner: held_[kalimdor] == (True, True)
          and resending(host, kalimdor, 3), 'the kind 3 Import did not wait')
    assert not resending(host, kalimdor, 13), 'the kind 3 crossing sent kind 13'
    host.call('debug_set_peer_call_outage', [False], database=eastern)
    stuck(kalimdor, eastern)
    fault(host, kalimdor, 'legacyKind3', False)
    fault(host, kalimdor, 'loseResult', False)
    host.call('operator_resolve_transfer', [held_legacy], database=kalimdor)
    arrives(kalimdor, eastern, held_legacy)

    # An Account or blob longer than its layout does not decode on the target: the Import is
    # refused before it writes anything, and the Character turns back.
    for name in ('trailingAccountByte', 'trailingBlobByte'):
        fault(host, eastern, name)
        refused = relocate(host, eastern, guid, forward)
        watch(host, shards, guid, lambda held_, owner: held_[eastern] == (True, False) and held_[kalimdor] == (False, False)
              and owner == eastern and relocation(host, eastern, refused) == 2, f'the {name} Import did not turn back')
        fault(host, eastern, name, False)
        assert 'does not decode' in refusal(host, eastern, refused), refusal(host, eastern, refused)
        assert host.rows(f'SELECT guid FROM game_world_entity WHERE guid = {guid}', eastern) == [[guid]]
        assert not host.rows(f'SELECT transfer_id FROM game_transfer_in WHERE character_guid = {guid}', kalimdor)
        host.call('debug_take_package_relocation', ['test_fixture', refused], database=eastern)
        settled(host, shards)

    # A Realm Shard on a Module without kind 13 answers the Moved as Undelivered; it resends until
    # the Realm Shard runs it, while the target holds the Character behind its arrival fence.
    host.call('debug_set_unknown_peer_call_kind', [13, True])
    moved = relocate(host, eastern, guid, forward)
    watch(host, shards, guid, lambda held_, owner: held_[kalimdor] == (True, True) and held_[eastern] == (False, False)
          and owner == eastern and resending(host, eastern, 13), 'the unknown Moved did not resend')
    host.call('debug_set_unknown_peer_call_kind', [13, False])
    arrives(eastern, kalimdor, moved)
    return guid


def check_loot_money(host, eastern, kalimdor, porter):
    """Corpse money goes to the Group members in the world near the looter, as vmangos
    HandleLootMoneyOpcode shares it: a member behind a source fence or logged out gets none, and
    its Transfer arriving or turning back adds none."""
    shards = (eastern, kalimdor)
    forward, backward = 5090670, 5090671

    def settle(source, target, id, outcome):
        watch(host, shards, porter, lambda held, owner: held[target if outcome == 1 else source] == (True, False)
              and held[source if outcome == 1 else target] == (False, False) and relocation(host, source, id) == outcome,
              f'relocation {id} did not settle')
        host.call('debug_take_package_relocation', ['test_fixture', id], database=source)

    settle(kalimdor, eastern, relocate(host, kalimdor, porter, backward), 1)
    purser = package_character(host, eastern, 'Purser', 'test_fixture')
    steward = package_character(host, eastern, 'Steward', 'test_fixture')
    expected = [purser]
    for member in (porter, steward):
        host.call('debug_emit_sessionless_group_intent', [purser, member, False], database=eastern)
        # The Realm processes each invitation and its acceptance asynchronously.
        expected.append(member)
        host.wait_until(lambda: sorted(row[0] for row in host.rows('SELECT character_guid FROM game_group_member', eastern))
                        == sorted(expected), f'Package Group member {member} did not join')
    host.sql('UPDATE game_creature_template SET money_min = 101, money_max = 101 WHERE entry = 51000', eastern)

    def stored(guid, shard=eastern):
        return host.rows(f'SELECT money FROM game_character WHERE guid = {guid}', shard)[0][0]

    def purse(guid):
        rows = host.rows(f'SELECT money FROM game_world_entity WHERE guid = {guid}', eastern)
        return rows[0][0] if rows else stored(guid)

    def loot(shares):
        before = {guid: purse(guid) for guid in (purser, porter, steward)}
        query = 'SELECT guid FROM game_world_entity WHERE entry = 51000'
        known = {row[0] for row in host.rows(query, eastern)}
        host.call('debug_spawn_at_feet', [purser, 51000, 3], database=eastern)
        (corpse,) = {row[0] for row in host.rows(query, eastern)} - known
        host.call('debug_apply_damage', [corpse, 1, purser], database=eastern)
        host.call('debug_kill_creature', [purser, corpse], database=eastern)
        host.call('gw_loot_money', [{'guid': purser, 'ownership': None}, corpse], database=eastern)
        paid = {guid: purse(guid) - before[guid] for guid in before}
        assert paid == {guid: shares.get(guid, 0) for guid in before}, paid
        assert host.rows(f'SELECT money FROM game_world_entity WHERE guid = {corpse}', eastern) == [[0]]

    loot({purser: 33, porter: 33, steward: 33})

    host.call('debug_set_peer_call_outage', [True], database=kalimdor)
    arriving = relocate(host, eastern, porter, forward)
    watch(host, shards, porter, lambda held, owner: held[eastern] == (True, True), 'the Import did not wait')
    before = stored(porter)
    loot({purser: 50, steward: 50})
    host.call('debug_set_peer_call_outage', [False], database=kalimdor)
    settle(eastern, kalimdor, arriving, 1)
    assert stored(porter, kalimdor) == before
    settle(kalimdor, eastern, relocate(host, kalimdor, porter, backward), 1)

    fault(host, eastern, 'loseImport')
    turned = relocate(host, eastern, porter, forward)
    watch(host, shards, porter, lambda held, owner: held[eastern] == (True, True), 'the lost Import left no fence')
    before = stored(porter)
    loot({purser: 50, steward: 50})
    fault(host, eastern, 'loseImport', False)
    host.call('operator_resolve_transfer', [turned], database=eastern)
    settle(eastern, kalimdor, turned, 2)
    assert purse(porter) == before

    host.call('debug_logout_character', [porter], database=eastern)
    loot({purser: 50, steward: 50})
    assert stored(porter) == before
