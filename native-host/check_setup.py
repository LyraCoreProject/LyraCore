import struct
from contextlib import contextmanager

from headless import creates


@contextmanager
def expect_refusal(reason, accepted):
    try:
        yield
    except RuntimeError as error:
        assert reason in str(error), str(error)
    else:
        raise AssertionError(accepted)


def register_worlds(host, worlds, *, west_start_map=False):
    for world in worlds:
        host.call('debug_seed_scenario_fixtures', database=world)
        host.sql('DELETE FROM game_character WHERE guid = 1', world)
        host.call('operator_add_peer_shard', [host.identity(world), world])
        host.call('operator_add_peer_shard', [host.identity(), 'realm'], database=world)
    if west_start_map:
        host.sql('UPDATE game_start_position SET map_id = 1 WHERE race_class = 257', worlds[1])
    host.call('operator_set_shard_role', [{'some': {'realm': host.identity(worlds[0])}}])
    for world in worlds:
        host.call('operator_set_shard_role', [{'some': {'world': host.identity()}}], database=world)
        for peer in worlds:
            if peer != world:
                host.call('operator_add_peer_shard', [host.identity(peer), peer], database=world)


def create_character(host, client, world, name):
    client.send(0x36, name.encode() + b'\0' + bytes([1, 1, 0, 0, 0, 0, 0, 0, 0]))
    assert client.read() == (0x3a, b'\x2e')
    return host.rows(f"SELECT guid FROM game_character WHERE name = '{name}'", world)[0][0]


def log_in(client, guid):
    client.send(0x3d, struct.pack('<Q', guid))
    packets = []
    while guid not in creates(packets):
        packets.append(client.read())
    client.collect()


def enter_east_character(host, account, world, name):
    client = host.connect(account.username)
    assert client.read()[0] == 0x1ee
    host.call('operator_set_character_start_map', [1, 1, 0])
    guid = create_character(host, client, world, name)
    host.sql(f'UPDATE game_character SET x = 0, y = 0, z = 0 WHERE guid = {guid}', world)
    log_in(client, guid)
    return client, guid


def install_instance_portals(host, worlds, portals, label):
    for shard in worlds:
        for trigger, origin, destination in portals:
            host.sql(f'INSERT INTO game_area_trigger (id,map_id,x,y,z,radius,box_length,box_width,box_height,box_yaw) '
                     f'VALUES ({trigger},{origin},1000,1000,0,10,0,0,0,0)', shard)
            host.sql(f"INSERT INTO game_areatrigger_teleport (trigger_id,target_map,x,y,z,o,name) "
                     f"VALUES ({trigger},{destination},1000,1000,0,0,'{label}')", shard)


def cross_instance_portal(client, guid, trigger):
    client.send(0xb4, struct.pack('<I', trigger))
    packets = []
    while guid not in creates(packets):
        packet = client.read()
        packets.append(packet)
        if packet[0] == 0x3e:
            client.send(0xdc)
    client.collect()


def set_sessionless_consent(host, world, guid, allowed, message):
    host.call('debug_set_sessionless_action_consent', [guid, allowed], database=world)
    host.wait_until(lambda: host.rows(f'SELECT active FROM game_package_party_authority WHERE guid = {guid}') == [[allowed]],
                    message)
