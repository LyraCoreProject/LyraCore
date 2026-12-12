import struct

from headless import creates


def roster(body):
    count = struct.unpack_from('<I', body)[0]
    offset = 4

    def string():
        nonlocal offset
        end = body.index(0, offset)
        result = body[offset:end].decode()
        offset = end + 1
        return result

    motd, info = string(), string()
    ranks = struct.unpack_from('<I', body, offset)[0]
    offset += 4 + 4 * ranks
    members = {}
    for _ in range(count):
        guid, online = struct.unpack_from('<QB', body, offset)
        offset += 9
        name = string()
        rank, level, cls, zone = struct.unpack_from('<IBBI', body, offset)
        offset += 10
        days = None if online else struct.unpack_from('<f', body, offset)[0]
        offset += 0 if online else 4
        members[guid] = (name, online, rank, level, cls, zone, days, string(), string())
    assert offset == len(body)
    return motd, info, members


def check(host, worlds, character, received):
    eastern, western = worlds
    _, client, guid = character('Guildalpha', 0)
    _, peer, peer_guid = character('Guildbeta', 1)
    host.wait_until(lambda: len(host.rows('SELECT guid FROM game_guild_character')) >= 4,
        'guild presence did not reach the Realm')

    # Guild commands never resend, and the ignores the invite checks ride the guild facts.
    def settled(shard):
        host.wait_until(lambda: not host.rows('SELECT id FROM game_peer_call WHERE kind = 8', shard)
            and not host.rows('SELECT guid FROM game_character_fact_report', shard)
            and not host.rows('SELECT guid FROM game_character_guild_fact_report', shard),
            'guild requests did not settle')

    def command(kind, name, result):
        return 0x93, struct.pack('<I', kind) + name.encode() + b'\0' + struct.pack('<I', result)

    def event(kind, strings=(), subject=0):
        body = bytes([kind, len(strings)]) + b''.join(s.encode() + b'\0' for s in strings)
        return 0x92, body + (struct.pack('<Q', subject) if subject else b'')

    def membership(expected):
        for shard in (None, *worlds):
            host.wait_until(lambda shard=shard: sorted(host.rows(
                f'SELECT character_guid FROM game_guild_member WHERE guild_id = {guild_id}', shard)) == sorted([[member] for member in expected]),
                f'guild membership differs on {shard}')

    client.send(0x95, struct.pack('<II', 0, 7) + b'.guild create "Across Guild"\0')
    host.wait_until(lambda: host.rows(f'SELECT guild_id FROM game_guild_member WHERE character_guid = {guid}'),
        'Realm did not create the guild')
    guild_id = host.rows(f'SELECT guild_id FROM game_guild_member WHERE character_guid = {guid}')[0][0]
    membership([guid])
    client.collect()
    peer.collect()

    peer.send(0x6c, b'Guildalpha\0')
    received(peer, 0x68)
    settled(western)
    client.send(0x82, b'Guildbeta\0')
    assert command(1, 'Guildbeta', 19) in received(client, 0x93)
    settled(eastern)
    assert not host.rows(f'SELECT target_guid FROM game_guild_invite WHERE target_guid = {peer_guid}')
    assert not any(op == 0x83 for op, _ in peer.collect())
    peer.send(0x6d, struct.pack('<Q', guid))
    received(peer, 0x68)
    settled(western)
    client.send(0x82, b'gUiLdBeTa\0')
    assert received(peer, 0x83) == [(0x83, b'Guildalpha\0Across Guild\0')]
    client.collect()
    client.send(0x82, b'Guildbeta\0')
    assert command(1, 'Guildbeta', 5) in received(client, 0x93)
    peer.send(0x84)
    membership([guid, peer_guid])
    client.collect()
    peer.collect()

    peer.send(0x91, b'Forbidden MOTD\0')
    assert command(1, '', 8) in received(peer, 0x93)
    client.send(0x91, b'Across continents\0')
    assert event(2, ['Across continents']) in received(peer, 0x92)
    client.collect()
    client.send(0x235, b'Guildbeta\0Private note\0')
    assert roster(received(client, 0x8a)[-1][1])[2][peer_guid][-1] == 'Private note'
    peer.collect()
    peer.send(0x89)
    motd, _, members = roster(received(peer, 0x8a)[-1][1])
    assert motd == 'Across continents'
    assert members[peer_guid][-1] == ''
    assert members[guid][:2] == ('Guildalpha', 1)
    assert members[peer_guid][:2] == ('Guildbeta', 1)

    def rank_refresh(connection, expected):
        packets = []
        host.wait_until(lambda: packets.extend(connection.collect())
            or any(op == 0x8a for op, _ in packets), 'rank refresh did not reach the World Shard')
        assert [op for op, _ in packets if op in (0x55, 0x8a)] == expected
        return roster(next(body for op, body in packets if op == 0x8a))[2]

    # At the five-rank minimum the editor still gets the query before the roster.
    client.send(0x233)
    assert rank_refresh(client, [0x55, 0x8a])[peer_guid][-1] == 'Private note'
    assert rank_refresh(peer, [0x8a])[peer_guid][-1] == ''

    client.send(0x95, struct.pack('<II', 3, 7) + b'Guild across Shards\0')
    assert b'Guild across Shards\0' in received(peer, 0x96)[-1][1]
    client.collect()
    client.send(0x95, struct.pack('<II', 4, 7) + b'Officers only\0')
    received(client, 0x96)
    assert not any(op == 0x96 and b'Officers only\0' in body for op, body in peer.collect())

    client.send(0x8b, b'Guildbeta\0')
    assert event(0, ['Guildalpha', 'Guildbeta', 'Member']) in received(peer, 0x92)
    membership([guid, peer_guid])
    client.collect()
    peer.collect()
    [[left]] = host.rows(f'SELECT world FROM game_character_directory WHERE guid = {peer_guid}')
    host.call('debug_teleport', [peer_guid, 0, 10, 0, 0, 0], database=western)
    received(peer, 0x3e, auto_ack=False)
    peer.send(0xdc)
    packets = []
    while peer_guid not in creates(packets):
        packets.append(peer.read())
    [[held]] = host.rows(f'SELECT world FROM game_character_directory WHERE guid = {peer_guid}')
    assert held != left
    host.wait_until(lambda: host.rows(f'SELECT world FROM game_party_character WHERE guid = {peer_guid}') == [[held]]
        and not host.rows('SELECT connection_id FROM game_native_transfer_pending', western),
        'guild member did not finish Transfer')
    settled(western)
    settled(eastern)
    crossing = [(opcode, body) for opcode, body in packets + peer.collect() + client.collect() if opcode == 0x92]
    assert not [body for _, body in crossing if body[0] in (2, 12, 13)], crossing
    host.sql(f'UPDATE game_world_entity SET zone_id = 14 WHERE guid = {peer_guid}', eastern)
    host.call('debug_set_level', [peer_guid, 37], database=eastern)
    host.wait_until(lambda: host.rows(f'SELECT level, zone FROM game_guild_character WHERE guid = {peer_guid}') == [[37, 14]],
        'the member\'s level and zone did not reach the Realm')
    [[account_id, [connection]]] = host.rows(f'SELECT account_id, connection_id FROM game_native_away WHERE character_guid = {peer_guid}')
    [[[world_hex]]] = host.rows(f'SELECT world FROM game_character_directory WHERE guid = {peer_guid}')
    world = {'__identity__': f'0x{int(world_hex, 16):064x}'}
    host.call('debug_native_drop_away', [account_id, connection])
    assert received(client, 0x92).count(event(13, ['Guildbeta'], peer_guid)) == 1
    assert host.rows(f'SELECT logout_micros FROM game_guild_character WHERE guid = {peer_guid}') != [[0]]
    client.send(0x89)
    offline = roster(received(client, 0x8a)[-1][1])[2][peer_guid]
    assert offline[:6] == ('Guildbeta', 0, 3, 37, 1, 14) and 0 <= offline[6] < 0.01, offline
    host.call('debug_native_away', [account_id, connection, world, peer_guid])
    membership([guid, peer_guid])
    peer.send(0x89)
    assert roster(received(peer, 0x8a)[-1][1])[2][peer_guid][2] == 3

    peer.send(0x4b)
    received(peer, 0x4d)
    client.collect()
    peer.send(0x38, struct.pack('<Q', peer_guid))
    assert received(peer, 0x3c) == [(0x3c, b'\x39')]
    membership([guid])
    client.send(0x8f)
    received(client, 0x92)
    membership([])
    for shard in (None, *worlds):
        host.wait_until(lambda shard=shard: not host.rows(f'SELECT guild_id FROM game_guild WHERE guild_id = {guild_id}', shard),
            'disbanded guild projection remained')
    client.send(0x4b)
    received(client, 0x4d)
    client.send(0x38, struct.pack('<Q', guid))
    assert received(client, 0x3c) == [(0x3c, b'\x39')]
    host.wait_until(lambda: not host.rows(f'SELECT guid FROM game_guild_character WHERE guid = {guid} OR guid = {peer_guid}'),
        'deleted Characters kept their Realm guild facts')
    client.close()
    peer.close()
    check_authority_ordering(host)


def check_authority_ordering(host):
    shard = host.add_database(guid_base=3_000_000_000)
    [operator_hex] = host.rows('SELECT identity FROM game_operator')[0][0]
    operator = {'__identity__': f'0x{int(operator_hex, 16):064x}'}
    host.call('operator_add_peer_shard', [operator, 'guild ordering fixture'], database=shard)
    host.call('operator_set_shard_role', [{'some': {'world': operator}}], database=shard)
    guid = 9_000_000_020

    def string(text):
        encoded = text.encode()
        return struct.pack('<I', len(encoded)) + encoded

    def membership(revision, guild_id, present):
        record = struct.pack('<QQIB', guid, revision, guild_id, 0 if present else 1)
        if present:
            record += struct.pack('<QII', guid, guild_id, 0) + string('Member') + string('') + string('')
            record += struct.pack('<Qq', 7, 0)
        return record

    def update(revision, members=(), empty_guild=None):
        snapshots = b'' if empty_guild is None else struct.pack('<IBII', empty_guild, 1, 0, 0)
        payload = struct.pack('<QI', revision, int(empty_guild is not None)) + snapshots
        payload += struct.pack('<I', len(members)) + b''.join(members)
        host.call('idc_world_guild_update', [list(payload)], database=shard)

    def stored():
        return host.rows(f'SELECT guild_id FROM game_guild_member WHERE character_guid = {guid}', shard)

    update(20, [membership(20, 22, True)])
    assert stored() == [[22]]
    update(30, empty_guild=11)
    assert stored() == [[22]], 'a former guild roster erased a newer membership'
    update(40, [membership(10, 11, False)])
    assert stored() == [[22]], 'an old membership removal used its newer enclosing roster revision'
    update(41, [membership(21, 22, False)])
    assert stored() == []
    update(50, [membership(20, 22, True)])
    assert stored() == [], 'a late membership revived a departed member'

    host.sql(f"INSERT INTO game_guild (guild_id,name_key,name,leader_guid,team,motd,info,emblem_style,emblem_color,border_style,border_color,background_color,created_micros) VALUES (33,'legacy guild','Legacy Guild',{guid},469,'','',0,0,0,0,0,0)", shard)
    try:
        update(51, empty_guild=33)
        raise AssertionError('a projection replaced a guild from before the Shard role')
    except RuntimeError as error:
        assert 'projection conflicts with a guild from before the Shard role' in str(error)
    assert host.rows('SELECT name FROM game_guild WHERE guild_id = 33', shard) == [['Legacy Guild']]
    assert not host.rows('SELECT revision FROM game_guild_projection WHERE guild_id = 33', shard)

    def guild_row(guild_id, name):
        row = struct.pack('<I', guild_id) + string(name.lower()) + string(name) + struct.pack('<QI', guid, 469)
        return row + string('') + string('') + struct.pack('<IIIIIq', 0, 0, 0, 0, 0, 0)

    def report(revision, guild_id, name, members=()):
        # A Peer Report, kind 4: no profiles, one guild with no ranks, memberships, an empty Group
        # part and no invitations.
        payload = struct.pack('<QI', revision, 0)
        payload += struct.pack('<IIB', 1, guild_id, 0) + guild_row(guild_id, name) + struct.pack('<I', 0)
        payload += struct.pack('<I', len(members)) + b''.join(members)
        payload += struct.pack('<IIIII', 0, 0, 0, 0, 0)
        host.call('idc_peer_report', [4, list(payload)], database=shard)

    report(52, 33, 'Realm Guild', [membership(52, 33, True)])
    assert host.rows('SELECT name FROM game_guild WHERE guild_id = 33', shard) == [['Legacy Guild']], \
        'a report replaced a guild from before the Shard role'
    assert stored() == [], 'a report projected a membership of a guild from before the Shard role'
    report(53, 34, 'Legacy Guild')
    assert not host.rows('SELECT name FROM game_guild WHERE guild_id = 34', shard), \
        'a report projected a guild with the name of a guild from before the Shard role'
    host.sql('DELETE FROM game_guild WHERE guild_id = 33', shard)

