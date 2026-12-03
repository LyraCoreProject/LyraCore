"""Realm Chat Lines for a Character that crosses World Shards: each arrives once, after arrival."""

import struct
import time

from headless import creates
from host import TRANSFER_SECONDS

PARTY, GUILD, RAID_WARNING = 0x01, 0x03, 0x58


def say(client, kind, message):
    client.send(0x95, struct.pack('<II', kind, 7) + message.encode() + b'\0')


def heard(packets, messages):
    """The lines among `packets` that carry one of `messages`, as (kind, message) in arrival order."""
    return [(body[0], message) for opcode, body in packets if opcode == 0x96
            for message in messages if message.encode() + b'\0' in body]


def check(host, worlds, character, received):
    eastern, western = worlds
    _, speaker, speaker_guid = character('Heldspeaker', 1)
    crosser_account, crosser, crosser_guid = character('Heldcrosser', 0)
    _, third, third_guid = character('Heldthird', 1)
    host.wait_until(lambda: all(host.rows(f'SELECT online FROM game_party_character WHERE guid = {guid}') == [[True]]
                                for guid in (speaker_guid, crosser_guid, third_guid)),
                    'presence did not reach the Realm')

    def members(guids):
        guild = host.rows(f'SELECT guild_id FROM game_guild_member WHERE character_guid = {speaker_guid}')
        return guild and all(sorted(host.rows(f'SELECT character_guid FROM game_guild_member WHERE guild_id = {guild[0][0]}',
                                              shard)) == sorted([guid] for guid in guids) for shard in (None, *worlds))

    say(speaker, 0, '.guild create "Held Lines"')
    host.wait_until(lambda: members([speaker_guid]), 'Realm did not create the guild')
    for name, client in (('Heldcrosser', crosser), ('Heldthird', third)):
        speaker.send(0x82, name.encode() + b'\0')
        received(client, 0x83)
        client.send(0x84)
    host.wait_until(lambda: members([speaker_guid, crosser_guid, third_guid]), 'guild membership did not settle')
    speaker.send(0x6e, b'Heldcrosser\0')
    received(crosser, 0x6f)
    crosser.send(0x72)
    host.wait_until(lambda: all(sorted(host.rows('SELECT character_guid FROM game_group_member', shard))
                                == sorted([[speaker_guid], [crosser_guid]]) for shard in (None, *worlds)),
                    'the group did not settle')
    speaker.send(0x28e)
    say(speaker, RAID_WARNING, 'raid formed')
    assert heard(received(crosser, 0x96), ['raid formed']) == [(RAID_WARNING, 'raid formed')]
    for client in (speaker, crosser, third):
        client.collect()

    connection = host.rows(f'SELECT connection_id FROM game_native_away WHERE account_id = {crosser_account.id}')[0][0][0]

    def point(world):
        """Makes the Realm Shard's directory name `world` for the crosser, as a directory move does."""
        identity = host.identity(world)
        host.sql(f"UPDATE game_character_directory SET world = {identity['__identity__']} WHERE guid = {crosser_guid}")
        host.call('debug_native_away', [crosser_account.id, connection, identity, crosser_guid])

    def fault(shard, name):
        host.call('debug_set_transfer_fault', [{'some': {name: []}} if name else {'none': []}], database=shard)

    def stall(source, target, map_id, fault_name='loseResult'):
        """Starts a Transfer that waits with the Character departed from `source`."""
        fault(source, fault_name)
        host.call('debug_teleport', [crosser_guid, map_id, 20, 0, 0, 0], database=source)
        crosser.collect(auto_ack=False)
        crosser.send(0xdc)
        imported = fault_name == 'loseResult'
        host.wait_until(lambda: host.rows('SELECT transfer_id FROM game_transfer_out', source)
                        and bool(host.rows('SELECT transfer_id FROM game_transfer_in', target)) == imported
                        and host.rows('SELECT connection_id FROM game_native_transfer_pending', source),
                        'the Transfer did not wait')
        fault(source, None)
        return host.rows('SELECT transfer_id FROM game_transfer_out', source)[0][0]

    def deliveries_settled():
        host.wait_until(lambda: not host.rows('SELECT id FROM game_realm_delivery'), 'Realm deliveries stayed queued',
                        timeout=TRANSFER_SECONDS + 1)

    def handed_back(count):
        host.wait_until(lambda: len(host.rows('SELECT id FROM game_realm_delivery')) == count,
                        'the source did not hand the lines back')

    def held(shard, count):
        host.wait_until(lambda: len(host.rows('SELECT id FROM game_world_held_line', shard)) == count,
                        'the target did not hold the lines')

    # A line on the source goes back to the Realm Shard, one on the target waits; 32 at most wait.
    deliveries_settled()
    transfer = stall(eastern, western, 1)
    say(speaker, PARTY, 'back one')
    say(speaker, RAID_WARNING, 'back two')
    handed_back(2)
    point(western)
    held_messages = [f'held {number:02}' for number in range(1, 35)]
    for number, message in enumerate(held_messages, 1):
        say(speaker, {32: PARTY, 33: RAID_WARNING}.get(number, GUILD), message)
    third.send(0x4b)
    received(third, 0x4d)
    held(western, 32)
    spoken = []
    host.wait_until(lambda: spoken.extend(speaker.collect())
                    or heard(spoken, held_messages[-1:]) and any(opcode == 0x92 and b'Heldthird' in body
                                                                  for opcode, body in spoken),
                    'the guild did not hear the last line and Heldthird sign off')
    point(eastern)
    host.call('operator_resolve_transfer', [transfer], database=eastern)
    arrival = []
    while crosser_guid not in creates(arrival):
        arrival.append(crosser.read())
    entered = len(arrival)
    expected = ['back one', 'back two', *held_messages[2:]]
    deadline = time.monotonic() + 5
    while len(heard(arrival, expected)) < len(expected) and time.monotonic() < deadline:
        arrival.extend(crosser.collect())
    # A handed-back line goes again until it lands, so once none is queued no copy can follow.
    deliveries_settled()
    arrival.extend(crosser.collect())
    lines = heard(arrival, held_messages + ['back one', 'back two'])
    assert not heard(arrival[:entered - 1], held_messages + ['back one', 'back two']), 'a line arrived before arrival'
    assert sorted(message for _, message in lines) == sorted(expected), lines
    assert [line for line in lines if line[1].startswith('back')] == [(PARTY, 'back one'), (RAID_WARNING, 'back two')]
    assert [line for line in lines if line[1].startswith('held')] == [
        ({32: PARTY, 33: RAID_WARNING}.get(number, GUILD), f'held {number:02}') for number in range(3, 35)]
    assert not any(opcode == 0x92 and b'Heldthird' in body for opcode, body in arrival), 'a Guild Event was held'
    host.wait_until(lambda: host.rows(f'SELECT character_guid FROM game_native_player WHERE character_guid = {crosser_guid}', western),
                    'the target did not adopt the crosser')
    assert not host.rows('SELECT id FROM game_world_held_line', western)

    # An unadopted Handoff drops its lines, and a login hears no line sent before it was online.
    transfer = stall(western, eastern, 0)
    point(eastern)
    say(speaker, GUILD, 'never heard')
    held(eastern, 1)
    point(western)
    sessions = len(host.rows('SELECT connection_id FROM game_native_world_connection', western))
    crosser.close()
    host.wait_until(lambda: len(host.rows('SELECT connection_id FROM game_native_world_connection', western)) == sessions - 1,
                    'the source kept the closed connection')
    host.call('operator_resolve_transfer', [transfer], database=western)
    host.wait_until(lambda: not host.rows('SELECT connection_id FROM game_native_handoff', eastern)
                    and not host.rows(f'SELECT account_id FROM game_native_away WHERE account_id = {crosser_account.id}'),
                    'the closed World Session did not settle on its target')
    assert not host.rows('SELECT id FROM game_world_held_line', eastern)
    say(speaker, GUILD, 'while offline')
    received(speaker, 0x96)
    crosser = host.connect('HELDCROSSER')
    assert crosser.read()[0] == 0x1ee
    crosser.send(0x3d, struct.pack('<Q', crosser_guid))
    login = []
    while crosser_guid not in creates(login):
        login.append(crosser.read())
    login.extend(crosser.collect())
    say(speaker, GUILD, 'after login')
    login.extend(received(crosser, 0x96))
    assert heard(login, ['never heard', 'while offline', 'after login']) == [(GUILD, 'after login')]
    connection = host.rows(f'SELECT connection_id FROM game_native_away WHERE account_id = {crosser_account.id}')[0][0][0]

    # A Transfer that turns back ends the World Session, so its handed-back line reaches no one.
    deliveries_settled()
    stall(eastern, western, 1, 'loseImport')
    say(speaker, GUILD, 'turned back')
    handed_back(1)
    host.call('operator_resolve_transfer', [host.rows('SELECT transfer_id FROM game_transfer_out', eastern)[0][0]],
              database=eastern)
    closing = []
    crosser.socket.settimeout(3)
    try:
        while True:
            closing.append(crosser.read())
    except EOFError:
        pass
    assert not heard(closing, ['turned back'])
    deliveries_settled()
    for shard in worlds:
        assert not host.rows('SELECT id FROM game_world_held_line', shard)
    speaker.send(0x4b)
    received(speaker, 0x4d)
