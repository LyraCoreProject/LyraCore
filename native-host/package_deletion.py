import struct

from headless import creates
from package_groups import package_character, shards


def gm_create_guild(host, world, leader):
    account = host.account('GUILDMAKER')
    host.sql(f'UPDATE game_account SET gm_level = 1 WHERE id = {account.id}')
    client = host.connect(account.username)
    assert client.read()[0] == 0x1ee
    host.call('operator_set_character_start_map', [1, 1, 0])
    client.send(0x36, b'Guildmaker\0' + bytes([1, 1, 0, 0, 0, 0, 0, 0, 0]))
    assert client.read() == (0x3a, b'\x2e')
    guid = host.rows("SELECT guid FROM game_character WHERE name = 'Guildmaker'", world)[0][0]
    host.sql(f'UPDATE game_character SET x = 0, y = 0, z = 0 WHERE guid = {guid}', world)
    client.send(0x3d, struct.pack('<Q', guid))
    packets = []
    while guid not in creates(packets):
        packets.append(client.read())
    client.collect()
    client.send(0x95, struct.pack('<II', 0, 7) + f'.guild create {leader} "Retirement Guild"'.encode() + b'\0')
    host.wait_until(lambda: host.rows("SELECT guild_id FROM game_guild WHERE name = 'Retirement Guild'"),
                    'guild creation did not reach the Realm')
    client.send(0x4b)
    host.wait_until(lambda: not host.rows('SELECT connection_id FROM game_native_player', world),
                    'Game Master did not log out')
    client.close()


def check(host):
    east, west = worlds = shards(host)
    alpha = package_character(host, east, 'Keeper')
    beta = package_character(host, west, 'Retiree')
    host.call('debug_emit_sessionless_group_intent', [alpha, beta, False], database=east)
    host.wait_until(lambda: len(host.rows('SELECT character_guid FROM game_group_member')) == 2, 'Group did not form')
    gm_create_guild(host, east, 'Keeper')
    host.wait_until(lambda: host.rows(f'SELECT guild_id FROM game_guild_member WHERE character_guid = {alpha}'),
                    'Package leader did not get a guild')
    host.call('debug_package_guild_action', [alpha, 'invite', beta], database=east)
    host.wait_until(lambda: [row[0][0] for row in host.rows(
        f'SELECT invitation FROM game_package_guild_invitation WHERE guid = {beta}', west)] == [0],
                    'Package guild invitation did not arrive')
    host.call('debug_package_guild_action', [beta, 'accept', 0], database=west)
    host.wait_until(lambda: all(len(host.rows('SELECT character_guid FROM game_guild_member', shard)) == 2
                               for shard in (None, *worlds)), 'guild did not project')

    def state(guid, shard):
        return [host.rows(f'SELECT * FROM {table} WHERE {key} = {guid}', shard) for table, key in (
            ('game_character', 'guid'), ('game_world_entity', 'guid'), ('game_item_instance', 'owner_guid'))]

    def refused(package, guid, shard, reason):
        before = state(guid, shard)
        try:
            host.call('debug_delete_package_character', [package, guid], database=shard)
            raise AssertionError('Package deletion was accepted')
        except RuntimeError as error:
            assert reason in str(error), str(error)
        assert state(guid, shard) == before, 'refused deletion changed the Character'

    refused('other', beta, west, 'another Package')
    refused('companions', alpha, east, 'Guild Leader')
    host.call('debug_set_sessionless_action_consent', [beta, False], database=west)
    host.wait_until(lambda: host.rows(f'SELECT active FROM game_package_party_authority WHERE guid = {beta}') == [[False]],
                    'revoked consent did not settle')
    host.call('operator_remove_peer_shard', [host.identity(west)])
    host.call('debug_delete_package_character', ['companions', beta], database=west)
    assert state(beta, west) == [[], [], []]
    assert host.rows(f'SELECT guid FROM game_character_directory WHERE guid = {beta}') == [[beta]]
    host.restart()
    for world in worlds:
        host.rows('SELECT guid FROM game_character', world)
    assert state(beta, west) == [[], [], []]
    host.call('operator_add_peer_shard', [host.identity(west), west])
    host.wait_until(lambda: not host.rows(f'SELECT guid FROM game_character_directory WHERE guid = {beta}'),
                    'deleted Character remained in the Realm directory', timeout=30)
    host.wait_until(lambda: all(not host.rows('SELECT character_guid FROM game_group_member', shard)
                               for shard in (None, *worlds)), 'deleted Character remained in its Group', timeout=20)
    host.wait_until(lambda: all(host.rows('SELECT character_guid FROM game_guild_member', shard) == [[alpha]]
                               for shard in (None, *worlds)), 'deleted Character remained in its guild', timeout=20)
    host.wait_until(lambda: all(host.rows(f'SELECT deleted FROM game_character_profile WHERE guid = {beta}', shard) == [[True]]
                               for shard in (None, *worlds)), 'deletion profile did not converge', timeout=20)
    assert not host.rows(f'SELECT guid FROM game_character_name WHERE guid = {beta}')
    replacement = package_character(host, east, 'Retiree')
    assert replacement != beta
    assert host.rows(f'SELECT guid FROM game_character_directory WHERE guid = {replacement}') == [[replacement]]
    host.call('debug_logout_character', [replacement], database=east)
    host.call('debug_delete_package_character', ['companions', replacement], database=east)
    assert state(replacement, east) == [[], [], []]
    host.wait_until(lambda: not host.rows(f'SELECT guid FROM game_character_directory WHERE guid = {replacement}'),
                    'Dormant Character remained in the Realm directory', timeout=30)
    assert all(not host.rows('SELECT connection_id FROM game_native_player', shard) for shard in worlds)
