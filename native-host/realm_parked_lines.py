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
    _, speaker, speaker_guid = character('Parkspeaker', 1)
    crosser_account, crosser, crosser_guid = character('Parkcrosser', 0)
    third_account, third, third_guid = character('Parkthird', 1)
    host.wait_until(lambda: all(host.rows(f'SELECT online FROM game_party_character WHERE guid = {guid}') == [[True]]
                                for guid in (speaker_guid, crosser_guid, third_guid)),
                    'presence did not reach the Realm')

    def members(guids):
        guild = host.rows(f'SELECT guild_id FROM game_guild_member WHERE character_guid = {speaker_guid}')
        return guild and all(sorted(host.rows(f'SELECT character_guid FROM game_guild_member WHERE guild_id = {guild[0][0]}',
                                              shard)) == sorted([guid] for guid in guids) for shard in (None, *worlds))

    say(speaker, 0, '.guild create "Parked Lines"')
    host.wait_until(lambda: members([speaker_guid]), 'Realm did not create the guild')
    for name, client in (('Parkcrosser', crosser), ('Parkthird', third)):
        speaker.send(0x82, name.encode() + b'\0')
        received(client, 0x83)
        client.send(0x84)
    host.wait_until(lambda: members([speaker_guid, crosser_guid, third_guid]), 'guild membership did not settle')
    speaker.send(0x6e, b'Parkcrosser\0')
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

    def connection():
        return host.rows(f'SELECT connection_id FROM game_native_away WHERE account_id = {crosser_account.id}')[0][0][0]

    def point(world):
        """Writes only the Realm Shard's directory entry and away record of the crosser to name `world`;
        unlike a directory move, it bumps no directory version and runs no party or replacement hook."""
        identity = host.identity(world)
        host.sql(f"UPDATE game_character_directory SET world = {identity['__identity__']} WHERE guid = {crosser_guid}")
        host.call('debug_native_away', [crosser_account.id, connection(), identity, crosser_guid])

    faults = {}

    def fault(shard, name):
        """Leaves `shard` holding only the Transfer fault `name`, or none."""
        held = faults.pop(str(shard), None)
        if held:
            host.call('debug_set_transfer_fault', [{held: []}, False], database=shard)
        if name:
            host.call('debug_set_transfer_fault', [{name: []}, True], database=shard)
            faults[str(shard)] = name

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

    def kept():
        return [row[0] for row in host.rows('SELECT id FROM game_realm_handed_back')]

    def parked(shard):
        return len(host.rows('SELECT id FROM game_world_parked_line', shard))

    def fan_outs():
        rows = host.rows("SELECT rows FROM game_debug_outbox_count WHERE lane = 'fan_out'")
        return rows[0][0] if rows else 0

    def settled():
        host.wait_until(lambda: not host.rows('SELECT id FROM game_realm_delivery')
                        and not host.rows('SELECT id FROM game_realm_fan_out WHERE answered = false')
                        and not kept(), 'Realm lines stayed queued', timeout=TRANSFER_SECONDS + 1)

    def arrive(expected, everything):
        """The crosser's lines among `everything` once it arrived and heard each of `expected`."""
        packets = []
        while crosser_guid not in creates(packets):
            packets.append(crosser.read())
        entered = len(packets)
        deadline = time.monotonic() + 5
        while len(heard(packets, expected)) < len(expected) and time.monotonic() < deadline:
            packets.extend(crosser.collect())
        settled()
        packets.extend(crosser.collect())
        assert not heard(packets[:entered - 1], everything), 'a line arrived before arrival'
        return packets, heard(packets, everything)

    # Kept by the Realm Shard, then parked: at adoption, 32 lines in spoken order, none ignored.
    settled()
    transfer = stall(eastern, western, 1)
    back = [(PARTY, 'back one'), (RAID_WARNING, 'back two'), (GUILD, 'back three')]
    for kind, message in back:
        say(speaker, kind, message)
        time.sleep(0.1)
    host.wait_until(lambda: len(kept()) == 3, 'the source did not hand the lines back')
    first, sent = set(kept()), fan_outs()
    host.wait_until(lambda: len(kept()) == 3 and not first & set(kept()), 'the Realm Shard did not look again', timeout=5)
    assert fan_outs() == sent, 'a kept line went back to the Shard that handed it back'
    host.sql(f"INSERT INTO game_character_contact (id,owner_guid,owner_identity,target_guid,is_ignore) "
             f"VALUES (5090950,{crosser_guid},0x{'00' * 32},{third_guid},true)", western)
    point(western)
    host.wait_until(lambda: parked(western) == 3, 'the kept lines were not parked on the target')
    say(third, GUILD, 'ignored')
    spoken = [({28: PARTY, 29: RAID_WARNING}.get(number, GUILD), f'park {number:02}') for number in range(1, 30)]
    for kind, message in spoken:
        say(speaker, kind, message)
    third.send(0x4b)
    received(third, 0x4d)
    lines = []
    host.wait_until(lambda: lines.extend(speaker.collect())
                    or heard(lines, ['park 29']) and any(opcode == 0x92 and b'Parkthird' in body for opcode, body in lines),
                    'the guild did not hear the last line and Parkthird sign off')
    # The speaker heard the last line in the reducer that parked it: 33 lines, the oldest dropped.
    assert parked(western) == 32
    point(eastern)
    host.call('operator_resolve_transfer', [transfer], database=eastern)
    everything = [message for _, message in back + spoken] + ['ignored']
    packets, lines = arrive([message for _, message in back[1:] + spoken], everything)
    assert lines == back[1:] + spoken, lines
    assert not any(opcode == 0x92 and b'Parkthird' in body for opcode, body in packets), 'a Guild Event was parked'
    host.wait_until(lambda: host.rows(f'SELECT character_guid FROM game_native_player WHERE character_guid = {crosser_guid}', western),
                    'the target did not adopt the crosser')

    def recheck(on):
        host.call('debug_set_handed_back_recheck', [on])

    # With the once-a-second look off, only the directory move itself sends kept lines on.
    settled()
    recheck(False)
    transfer = stall(western, eastern, 0)
    for message in ('hook one', 'hook two'):
        say(speaker, PARTY, message)
        time.sleep(0.1)
    host.wait_until(lambda: len(kept()) == 2, 'the source did not hand the lines back')
    host.call('operator_resolve_transfer', [transfer], database=western)
    _, lines = arrive(['hook one', 'hook two'], ['hook one', 'hook two'])
    assert lines == [(PARTY, 'hook one'), (PARTY, 'hook two')], lines
    recheck(True)

    # A line that reaches the source after a Transfer released the connection goes back, and on.
    settled()
    host.call('debug_set_peer_call_outage', [True], database=eastern)
    say(speaker, GUILD, 'late one')
    host.wait_until(lambda: host.rows('SELECT id FROM game_realm_fan_out_retry'), 'the source did not refuse the line')
    gone = connection()
    host.call('debug_teleport', [crosser_guid, 1, 20, 0, 0, 0], database=eastern)
    crosser.collect(auto_ack=False)
    crosser.send(0xdc)
    late = []
    while crosser_guid not in creates(late):
        late.append(crosser.read())
    host.wait_until(lambda: host.rows('SELECT connection FROM game_world_released_connection', eastern)
                    and all(row[0][0] != gone for row in host.rows('SELECT connection_id FROM game_native_world_connection', eastern)),
                    'the source did not release the connection')
    host.call('debug_set_peer_call_outage', [False], database=eastern)
    host.wait_until(lambda: late.extend(crosser.collect()) or heard(late, ['late one']), 'the late line did not arrive')
    settled()
    late.extend(crosser.collect())
    assert heard(late, ['late one']) == [(GUILD, 'late one')]

    # An unadopted Handoff drops its lines, and a login hears no line spoken before it was online.
    settled()
    transfer = stall(western, eastern, 0)
    point(eastern)
    say(speaker, GUILD, 'never heard')
    host.wait_until(lambda: parked(eastern) == 1, 'the target did not park the line')
    point(western)
    gone = connection()
    crosser.close()
    host.wait_until(lambda: all(row[0][0] != gone for row in host.rows('SELECT connection_id FROM game_native_world_connection', western)),
                    'the source kept the closed connection')
    host.call('operator_resolve_transfer', [transfer], database=western)
    host.wait_until(lambda: not host.rows('SELECT connection_id FROM game_native_handoff', eastern)
                    and not host.rows(f'SELECT account_id FROM game_native_away WHERE account_id = {crosser_account.id}'),
                    'the closed World Session did not settle on its target')
    # Well inside the 30 s a line stays parked, so the Handoff's end dropped it.
    assert parked(eastern) == 0
    say(speaker, GUILD, 'while offline')
    received(speaker, 0x96)
    crosser = host.connect('PARKCROSSER')
    assert crosser.read()[0] == 0x1ee
    crosser.send(0x3d, struct.pack('<Q', crosser_guid))
    login = []
    while crosser_guid not in creates(login):
        login.append(crosser.read())
    # The Realm Shard addresses the new connection once the World Shard reports the Character.
    host.wait_until(lambda: host.rows(f'SELECT online, connection FROM game_party_character WHERE guid = {crosser_guid}')
                    == [[True, connection()]], 'the presence of the Character did not reach the Realm Shard')
    login.extend(crosser.collect())
    say(speaker, GUILD, 'after login')
    login.extend(received(crosser, 0x96))
    assert heard(login, ['never heard', 'while offline', 'after login']) == [(GUILD, 'after login')]

    # A Transfer that turns back ends the World Session, and the Realm Shard drops what it kept at
    # once, with the once-a-second look off.
    settled()
    recheck(False)
    stall(eastern, western, 1, 'loseImport')
    say(speaker, GUILD, 'turned back')
    host.wait_until(lambda: len(kept()) == 1, 'the source did not hand the line back')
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
    host.wait_until(lambda: not kept(), 'the Realm Shard kept a line for an ended World Session', timeout=5)
    recheck(True)
    settled()
    for shard in worlds:
        assert parked(shard) == 0
    check_lines_before_the_end(host, western, speaker, third_account, third, third_guid, received)
    settled()
    speaker.send(0x4b)
    received(speaker, 0x4d)


def check_lines_before_the_end(host, world, speaker, account, client, guid, received):
    """A guild and a party line behind a waiting queue reach the members when their speaker, at
    Character selection on `client`, logs in, speaks and at once logs out or closes its connection."""

    def enter():
        client.send(0x3d, struct.pack('<Q', guid))
        packets = []
        while guid not in creates(packets):
            packets.append(client.read())
        client.collect()
        host.wait_until(lambda: host.rows(f'SELECT online FROM game_party_character WHERE guid = {guid}') == [[True]],
                        'presence did not reach the Realm')

    def waiting():
        return len(host.rows('SELECT id FROM game_peer_call WHERE kind = 7', world))

    def end_behind_queue(lines, end):
        speaker.collect()
        # Preference writes of no World Session: the Realm Shard refuses each, and nothing resends them.
        update = struct.pack('<QQ16xQB', 0, 0, 1, 2)
        host.call('debug_queue_peer_calls', [host.identity(), 69, list(update), 200], database=world)
        for kind, message in lines:
            say(client, kind, message)
        end()
        host.wait_until(lambda: not host.rows(f'SELECT connection_id FROM game_native_player WHERE character_guid = {guid}', world),
                        'the World Session did not end', interval=0)
        assert waiting(), 'no line waited when the World Session ended'

    def heard_once(lines):
        messages = [message for _, message in lines]
        packets = []
        while True:
            # Read in this order: the record may go only once no line waits.
            held = away()
            if not waiting():
                break
            assert held, 'the end of the World Session overtook a waiting line'
        host.wait_until(lambda: packets.extend(speaker.collect()) or len(heard(packets, messages)) >= len(lines),
                        'a line sent before the World Session ended was lost')
        return lambda: packets.extend(speaker.collect()) or heard(packets, messages) == lines

    def away():
        return host.rows(f'SELECT connection_id FROM game_native_away WHERE account_id = {account.id}')

    enter()
    speaker.send(0x6e, b'Parkthird\0')
    received(client, 0x6f)
    client.send(0x72)
    host.wait_until(lambda: [guid] in host.rows('SELECT character_guid FROM game_group_member', world),
                    'the group did not settle')

    lines = [(GUILD, 'guild then logout'), (PARTY, 'party then logout')]
    end_behind_queue(lines, lambda: client.send(0x4b))
    once = heard_once(lines)
    received(client, 0x4d)
    assert not away(), 'the logout left an away World Session'
    assert once(), 'a line before the logout was not heard exactly once'

    def close():
        # A closed socket can drop what the Host has not read yet.
        host.wait_until(lambda: waiting() == 2, 'the lines did not reach the queue', interval=0)
        client.close()

    # The same Character comes back on another connection while the lines still wait.
    enter()
    lines = [(GUILD, 'guild then close'), (PARTY, 'party then close')]
    end_behind_queue(lines, close)
    client = host.connect(account.username)
    once = heard_once(lines)
    opcode, body = client.read()
    while (opcode, body[:1]) != (0x1ee, b'\x0c'):
        opcode, body = client.read()
    enter()
    assert once(), 'a line before the close was not heard exactly once'
    say(client, GUILD, 'guild from the new connection')
    received(client, 0x96)
    client.send(0x4b)
    received(client, 0x4d)
