"""Travel and death on a build 5875 Realm.

Use two fresh Human warriors. Set WALK_TRAVEL_CHARACTERS to their comma-separated
names after granting GM access to both Accounts. The second Character observes
and enters a separate Instance. Leave room on the second Account for an Orc
warrior. Staff commands arrange fixture placement, levels and fare money.
"""

import math
import os
import re
from struct import pack, unpack_from
import time

from headless import creates_for, out_of_range, packed_guid, teleport_ack
from paths.dungeon_raid import FACTORY, attackers
from walk_client import check
from walk_wire import u32, updates

EXCLUSIVE = 'Kills attackers near the Goldshire containers, where class_progression needs a living boar.'

FARLEY = 295
SPIRIT_HEALER = 6491
VISIBLE_TO_GHOSTS = 2
THOR, DUNGAR = 523, 352
SENTINEL_HILL, STORMWIND = 4, 2
FARE = 110
GOLDSHIRE_INN = (-9462.66, 16.19, 57.05)
WESTFALL_GRAVEYARD = (-10546.90, 1197.24, 31.73)
WESTFALL_LANDING = (-10628.90, 1036.68, 34.06)
STORMWIND_LANDING = (-8840.56, 489.70, 109.61)
DEADMINES_ENTRANCE = (-11208.50, 1685.34, 25.76)
DEADMINES_EXIT = (-14.36, -393.38, 64.56)
FACTORY_APPROACH = ((-36, -384, 57), (-64, -390, 55), (-94, -399, 58),
                    (-121, -409, 59), (-150, -412, 60), (-171, -430, 58),
                    (-179, -449, 55), FACTORY)
FACTORY_LEVER = 101831
WATER_BARREL, FOOD_CRATE = 3658, 3719
# Elwynn has 37 spots for one of these and fills 17 at a time. The Goldshire inn holds one spot.
# These are the next six, in walking order. The third point from the end only splits a long leg.
CONTAINER_SPOTS = ((-9500.53, 81.37, 57.46), (-9630.97, -53.88, 44.63),
                   (-9379.27, -115.02, 58.73), (-9307.25, -291.37, 70.43),
                   (-9312, 0, 62), (-9316.71, 290.29, 70.54), (-9258.88, 355.38, 76.69))
HEARTHSTONE, HEARTH_SPELL = 6948, 8690
GM, GHOST = 0x08, 0x10
IN_COMBAT = 0x80000
OPENING = 22810


def place_from_packets(player, packets):
    transfers = []
    for op, body in packets:
        if op == 0xc7 and packed_guid(body) == player.guid:
            offset = 1 + body[0].bit_count()
            player.point = unpack_from('<3f', body, offset + 12)
            transfers.append((player.map, player.point))
        elif op == 0x3e:
            player.map, *position = unpack_from('<I3f', body)
            player.point = tuple(position)
            transfers.append((player.map, player.point))
    return transfers


def require_alive(player, where):
    health = player.me.get(22, 0)
    ghost = bool(player.me.get(190, 0) & GHOST)
    check(health and not ghost, f'Character dead {where}, health={health}, ghost={ghost}')


def stage(player, name, map_id, point):
    start = len(player.events)
    player.chat('.tele ' + name)
    transfers = place_from_packets(player, player.events[start:])
    check(transfers and player.map == map_id and math.dist(player.point, point) < 3,
          f'.tele {name} landed at {transfers}')
    require_alive(player, f'after staging at {name}')
    return f'map={player.map}, xyz={tuple(round(v, 2) for v in player.point)}'


def enter(player, name, race=1):
    player.logon()
    player.name = name
    player.identity = player.roster().get(name)
    check(player.identity and player.identity[1:3] == (race, 1),
          'fixture must be a warrior of the requested race on this Account')
    player.guid = player.identity[0]
    return player.enter()


def walk_points(player, points):
    for point in points:
        player.move(point)


def npc(player, entry):
    player.collect()
    guid = player.nearest(entry)
    check(guid is not None, f'no living creature entry={entry} near {player.point}')
    player.approach(guid)
    return guid


def gossip_confirm(player, guid, word, reply):
    op, body = player.gossip(guid)
    check(op == 0x17d, f'creature gossip reply={op:#x}')
    offset = 16
    for _ in range(u32(body, 12)):
        option = u32(body, offset)
        end = body.index(0, offset + 6)
        if word in body[offset + 6:end].lower():
            player.request(0x17c, pack('<QI', guid, option), reply, pack('<Q', guid))
            return
        offset = end + 1
    raise ValueError(f'creature gossip had no option containing {word.decode()!r}')


def bind(player):
    innkeeper = npc(player, FARLEY)
    gossip_confirm(player, innkeeper, b'home', 0x2eb)
    player.send(0x1b5, pack('<Q', innkeeper))
    player.collect()
    updates = player.packets(0x155)
    check(len(updates) == 1, f'CMSG_BINDER_ACTIVATE produced {len(updates)} bind updates')
    x, y, z, map_id, area = unpack_from('<3fII', updates[0])
    point = (x, y, z)
    check(map_id == 0 and area > 0 and math.dist(point, player.point) < 4
          and math.dist(point, GOLDSHIRE_INN) < 8, f'bind map={map_id} area={area} xyz={point}')
    check(player.packets(0x158) == [pack('<QI', innkeeper, area)] and player.count(HEARTHSTONE) == 1,
          'missing SMSG_PLAYERBOUND or one Hearthstone')
    return map_id, area, point


def hearth_request(player):
    slot, item = next((slot, guid) for slot, guid in player.bags().items()
                      if player.fields[guid][3] == HEARTHSTONE)
    player.send(0xab, bytes([255, slot, 0, 0, 0]))
    return item


def take_hearth(player, home):
    require_alive(player, 'before Hearthstone use')
    start = player.point
    check(player.map != home[0] or math.dist(start, home[2]) > 50,
          f'Hearthstone must be tested away from the bind point, at {start}')
    item = hearth_request(player)
    while True:
        transfers = place_from_packets(player, player.collect())
        items = ['YOU_ARE_DEAD' if body[0] == 0x26 else hex(body[0]) for body in player.packets(0x112)]
        errors = [body.hex() for body in player.packets(0x130) if len(body) > 5]
        check(not items and not errors, f'Hearthstone item refusals={items}, cast failures={errors}')
        if transfers:
            break
        time.sleep(0.25)
    map_id, point = transfers[-1]
    check(map_id == home[0] and math.dist(point, home[2]) < 4,
          f'Hearthstone landed at map={map_id} xyz={point}, bind={home}')
    before = len(player.events)
    hearth_request(player)
    repeat = player.collect()
    refusal = pack('<IBB', HEARTH_SPELL, 2, 0x3c)  # SPELL_FAILED_NOT_READY
    cooldown = (pack('<QI', item, HEARTH_SPELL) in player.packets(0xb0)
                or any(op == 0x134 and u32(body, 8) == HEARTH_SPELL and u32(body, 12) > 0
                       for op, body in player.events[:before] if len(body) >= 16))
    check((0x130, refusal) in repeat and not place_from_packets(player, repeat),
          f'immediate reuse cast results={[body.hex() for op, body in repeat if op == 0x130]}, '
          f'cooldown packet={cooldown}')
    return f'Hearthstone at bind map={map_id}, xyz={tuple(round(v, 2) for v in point)}, reuse refused'


def learn_taxi(player, entry, node):
    require_alive(player, f'before learning node {node}')
    master = npc(player, entry)
    target = pack('<Q', master)
    initial = player.request(0x1aa, target, 0x1ab, target)
    player.send(0x1ac, target)
    player.collect()
    check(initial == target + b'\x00' and player.packets(0x1af) == [b'']
          and player.packets(0x1ab)[-1:] == [target + b'\x01'],
          f'node={node}, initial status={initial[-1:]!r}, new path packets={len(player.packets(0x1af))}')
    menu = player.request(0x1ac, target, 0x1a9)
    check(menu[:16] == pack('<IQI', 1, master, node), f'taxi menu header={menu[:16].hex()}')
    return f'SMSG_NEW_TAXI_PATH, node={node} now known'


def fly(player, entry, source, destination):
    check(player.me.get(22, 0) and not player.me.get(190, 0) & GHOST,
          'Character must be alive before booking a flight')
    master = npc(player, entry)
    menu = player.request(0x1ac, pack('<Q', master), 0x1a9)
    mask = u32(menu, 16 + 4 * ((destination - 1) // 32))
    check(u32(menu, 12) == source and mask & (1 << ((destination - 1) % 32)),
          f'taxi source={u32(menu, 12)}, destination={destination} absent from mask {mask:#x}')
    balance = player.me.get(1176, 0)
    player.send(0x1ad, pack('<QII', master, source, destination))
    player.collect()
    replies = [u32(body) for body in player.packets(0x1ae)]
    check(replies == [0] and player.me.get(133, 0) != 0,
          f'CMSG_ACTIVATETAXI replies={replies}, mount={player.me.get(133, 0)}')
    check(balance - player.me.get(1176, 0) == FARE,
          f'taxi booking debited {balance - player.me.get(1176, 0)} copper, wanted {FARE}')
    return balance - FARE, taxi_spline(player)


def taxi_spline(player):
    body = next((b for b in player.packets(0xdd) if packed_guid(b) == player.guid), None)
    check(body is not None, 'no SMSG_MONSTER_MOVE taxi spline for the passenger')
    offset = 1 + body[0].bit_count()
    duration, vertices = unpack_from('<II', body, offset + 21)
    check(duration > 0 and vertices > 1, f'taxi spline duration={duration}, vertices={vertices}')
    return unpack_from('<3f', body, offset), duration


def land(player, point, balance):
    transfers = []
    while player.me.get(133, 0) or not transfers:
        transfers.extend(place_from_packets(player, player.collect()))
        if player.me.get(133, 0) or not transfers:
            time.sleep(0.25)
    check(player.map == 0 and math.dist(player.point, point) < 4,
          f'taxi landed at map={player.map} xyz={player.point}')
    check(player.me.get(1176, 0) == balance,
          f'taxi expected balance={balance}, actual={player.me.get(1176, 0)}')
    return f'dismounted at {tuple(round(v, 2) for v in player.point)}, fare {FARE} copper'


def acknowledge_death_movement(player):
    controls = {0xe8: 0xe9, 0xea: 0xeb, 0xde: 0x2d0, 0xdf: 0x2d0, 0xe2: 0xe3}
    for op, body in player.events[:]:
        if op not in controls or packed_guid(body) != player.guid:
            continue
        counter = u32(body, 1 + body[0].bit_count())
        movement = pack('<II4fI', 0, int(time.monotonic() * 1000) & 0xffffffff,
                        *player.point, 0, 0)
        extra = pack('<I', int(op == 0xde)) if op in (0xde, 0xdf) else b''
        if op == 0xe2:
            extra = body[-4:]
        player.send(controls[op], pack('<QI', player.guid, counter) + movement + extra)
    player.collect()


def die(player, observer=None):
    require_alive(player, 'before moving to the Young Goretusk')
    player.move((-10541, 1199, 32.3))
    # Young Goretusks also spawn away from the graveyard. Stay near this one so
    # a living observer at the graveyard witnesses both sides of the release.
    while True:
        target = player.nearest(454)
        if target and math.dist(player.point, player.points[target]) < 35:
            break
        time.sleep(1)
        player.collect()
    require_alive(player, 'before attacking the Young Goretusk')
    player.approach(target)
    player.send(0x141, pack('<Q', target))
    attack = pack('<QQ', target, player.guid)
    engaged_by = time.monotonic() + 15
    while attack not in player.packets(0x143) and player.me.get(22, 0):
        packets = player.collect()
        check(attack in player.packets(0x143) or time.monotonic() < engaged_by,
              f'Young Goretusk did not retaliate, health={player.me.get(22)}, '
              f'target health={player.fields.get(target, {}).get(22)}')
        if any(op in (0x145, 0x146) for op, _ in packets):
            player.approach(target)
        time.sleep(0.25)
    player.send(0x142)
    if observer:
        observer.collect()
        check(player.guid in observer.types, 'living observer could not see Character before release')
    while player.me.get(22, 0):
        player.receive()
    acknowledge_death_movement(player)
    return f'health=0 after engaging creature entry=454 at {tuple(round(v, 2) for v in player.point)}'


def learn_as_ghost(player, died_at):
    """Ask what the 1.12 client asks before it acknowledges the teleport to the graveyard.

    It asks once for each: an unanswered creature stays "Unknown" and will not talk to a ghost, and
    without the corpse's place the client never offers to reclaim it.
    """
    healer = player.nearest(SPIRIT_HEALER)
    check(healer is not None, 'no Spirit Healer visible from the graveyard')
    player.send(0x60, pack('<IQ', SPIRIT_HEALER, healer))
    player.send(0x216)
    replies = player.collect(auto_ack=False)
    record = next((body for op, body in replies if op == 0x61), b'')
    # Four names and the subname precede the type flags.
    texts = record[4:].split(b'\0', 5)
    check(record[:4] == pack('<I', SPIRIT_HEALER) and texts[0] == b'Spirit Healer'
          and u32(texts[5]) & VISIBLE_TO_GHOSTS,
          f'before the teleport acknowledgement, Spirit Healer query response={record.hex()}')
    corpse = next((body for op, body in replies if op == 0x216), b'')
    check(len(corpse) == 21 and corpse[0] == 1
          and math.dist(unpack_from('<3f', corpse, 5), died_at) < 5,
          f'before the teleport acknowledgement, corpse query response={corpse.hex()}, '
          f'died at {died_at}')


def release(player):
    died_at = player.point
    player.send(0x15a)
    packets = player.collect(auto_ack=False)
    transfers = place_from_packets(player, packets)
    learn_as_ghost(player, died_at)
    for op, body in packets:
        if op == 0xc7 and packed_guid(body) == player.guid:
            player.send(0xc7, teleport_ack(body))
    acknowledge_death_movement(player)
    check(player.me.get(190, 0) & GHOST and transfers and player.map == 0
          and math.dist(player.point, WESTFALL_GRAVEYARD) < 5,
          f'release transfers={transfers}, player flags={player.me.get(190, 0):#x}')
    delay = player.packets(0x269)
    check(len(delay) == 1, f'expected corpse reclaim delay, received {len(delay)} packets')
    return time.monotonic() + u32(delay[0]) / 1000


def reclaim(player, ready_at):
    corpse = player.request(0x216, b'', 0x216)
    check(len(corpse) == 21 and corpse[0] == 1, f'corpse query response={corpse.hex()}')
    map_id, *point, corpse_map = unpack_from('<I3fI', corpse, 1)
    check(map_id == corpse_map == player.map, f'corpse maps={map_id}/{corpse_map}')
    player.move(tuple(point))
    guid = next((g for g, kind in player.types.items()
                 if kind == 7 and player.fields[g].get(6, 0) == (player.guid & 0xffffffff)
                 and player.fields[g].get(7, 0) == player.guid >> 32), None)
    check(guid is not None, f'own corpse not visible at marker {point}')
    time.sleep(max(0, ready_at - time.monotonic()))
    player.send(0x1d2, pack('<Q', guid))
    player.collect()
    acknowledge_death_movement(player)
    check(player.me.get(22, 0) > 0 and not player.me.get(190, 0) & GHOST,
          f'CMSG_RECLAIM_CORPSE health={player.me.get(22)}, player flags={player.me.get(190, 0):#x}')
    return f'reclaimed corpse at {tuple(round(v, 2) for v in point)}, health={player.me[22]}'


def spirit_healer(player):
    healer = npc(player, SPIRIT_HEALER)
    gossip_confirm(player, healer, b'life', 0x222)
    equipment = [player.slot(slot) for slot in range(19)]
    before = {item: (fields.get(46, 0), fields[47]) for item in equipment
              if (fields := player.fields.get(item, {})).get(47, 0)}
    check(any(current > 0 for current, _ in before.values()), 'no equipped Item with durability')
    player.send(0x21c, pack('<Q', healer))
    player.collect()
    acknowledge_death_movement(player)
    check(player.me.get(22, 0) > 0 and not player.me.get(190, 0) & GHOST,
          'CMSG_SPIRIT_HEALER_ACTIVATE left the Character a ghost')
    losses = [(current, player.fields[item].get(46, 0), maximum)
              for item, (current, maximum) in before.items()]
    check(15007 in [player.me.get(field) for field in range(47, 95)],
          f'resurrected, durability before/after/max={losses}, no Resurrection Sickness aura')
    check(all(after == max(0, current - max(1, maximum // 4))
              for current, after, maximum in losses),
          f'expected 25% of maximum durability lost, before/after/max={losses}')
    return f'Resurrection Sickness aura 15007, durability before/after/max={losses}'


def gameobject(player, *entries):
    choices = [guid for guid, kind in player.types.items() if kind == 5
               and player.fields[guid].get(3) in entries and guid in player.points]
    return min(choices, key=lambda guid: math.dist(player.point, player.points[guid]), default=None)


def clear_container_combat(player):
    player.collect()
    deadline = time.monotonic() + 10
    while player.me.get(46, 0) & IN_COMBAT:
        require_alive(player, 'near the container')
        check(time.monotonic() < deadline, 'Character still in combat near the container')
        for guid in sorted(attackers(player)):
            if player.types.get(guid) == 3 and player.fields[guid].get(22):
                player.target(guid)
                player.chat('.kill')
        if player.me.get(46, 0) & IN_COMBAT:
            time.sleep(0.25)
            player.collect()
    require_alive(player, 'near the container')


def chest(player):
    try:
        return open_container(player)
    finally:
        clear_container_combat(player)


def open_container(player):
    clear_container_combat(player)
    spots = iter(CONTAINER_SPOTS)
    while (guid := gameobject(player, WATER_BARREL, FOOD_CRATE)) is None:
        spot = next(spots, None)
        check(spot is not None, 'no Water Barrel or Food Crate in the seven spots nearest '
              'the Goldshire inn; about 1 Realm in 133 fills none of them')
        player.move(spot)
        clear_container_combat(player)
    found = f'entry={player.fields[guid].get(3)} at {player.points[guid]}'
    player.approach(guid)
    target = pack('<Q', guid)
    raw = guid.to_bytes(8, 'little')
    mask = sum(1 << index for index, value in enumerate(raw) if value)
    opening = pack('<IHB', OPENING, 0x0800, mask) + bytes(value for value in raw if value)
    interrupted = pack('<IBB', OPENING, 2, 0x23)
    for attempt in range(3):
        clear_container_combat(player)
        prior_attackers = attackers(player)
        start = len(player.events)
        player.send(0xb1, target)
        player.send(0x12e, opening)
        while True:
            player.collect()
            require_alive(player, 'while opening the container')
            packets = player.events[start:]
            contents = [body for op, body in packets if op == 0x160 and body.startswith(target)]
            errors = [body for op, body in packets if op == 0x130 and len(body) > 5]
            if errors or contents:
                break
            time.sleep(0.25)
        if not errors:
            break
        under_attack = player.me.get(46, 0) & IN_COMBAT or attackers(player) - prior_attackers
        check(attempt < 2 and errors == [interrupted] and under_attack and not contents,
              f'Opening - No Text cast refusals={[body.hex() for body in errors]}')
    check(len(contents) == 1 and len(contents[0]) >= 14 and contents[0][8] != 0,
          f'container loot replies={[body.hex() for body in contents]}')
    player.release(guid)
    return f'SMSG_LOOT_RESPONSE {found}, item slots={contents[0][13]}'


def deadmines_mouth(client):
    client.chat('.level 50')
    check(client.me.get(34) == 50, 'level 50 needed for safe fixture approach')
    stage(client, 'westfall_coast', 0, (-11390, 1590, 6))
    walk_points(client, [(-11300, 1545, 36), (-11184, 1510, 26), (-11132, 1520, 29),
                         (-11102, 1518, 36), (-11084, 1526, 43), (-11111, 1549, 39),
                         (-11135, 1550, 34), (-11157, 1581, 31), (-11181, 1615, 29),
                         (-11206, 1652, 25)])
    return f'walked to the tunnel before trigger 78 at {client.point}'

def portal(player, trigger, point, destination_map):
    player.move(point)
    check(player.me.get(22, 0) and not player.me.get(190, 0) & GHOST,
          f'Character died before reaching trigger {trigger}')
    start = len(player.events)
    player.send(0xb4, pack('<I', trigger))
    deadline = time.monotonic() + 8
    while True:
        player.collect()
        packets = player.events[start:]
        transfers = place_from_packets(player, packets)
        if transfers and creates_for(packets, player.guid):
            check(player.map == destination_map,
                  f'trigger {trigger} landed on map={player.map}, expected {destination_map}')
            return f'trigger={trigger}, map={player.map}, xyz={tuple(round(v, 2) for v in player.point)}'
        notices = [body[4:] if op == 0x2b8 else body
                   for op, body in packets if op in (0x1cb, 0x2b8)]
        if notices or player.packets(0x40) or time.monotonic() >= deadline:
            break
        time.sleep(0.25)
    raise ValueError(f'CMSG_AREATRIGGER {trigger} transfer={transfers}, '
                     f'notices={[body.rstrip(bytes(1)).decode(errors="replace") for body in notices]}, '
                     f'transfer refusal={[body.hex() for body in player.packets(0x40)]}, '
                     f'Realm position={reported_position(player, language=7)}')


def protected_walk(players, points):
    try:
        for player in players:
            player.chat('.god on')
            check(player.me.get(190, 0) & GM, 'could not arrange safe passage through the mobs')
        for player in players:
            walk_points(player, points)
    finally:
        for player in players:
            player.chat('.god off')
    for player in players:
        check(player.me.get(22, 0) and not player.me.get(190, 0) & (GM | GHOST),
              'expected a living Character with damage protection off after fixture placement')


def factory_levers(first, second):
    first.collect()
    second.collect()
    first_lever, second_lever = (gameobject(client, FACTORY_LEVER) for client in (first, second))
    check(first_lever and second_lever and first_lever != second_lever
          and first_lever not in second.types and second_lever not in first.types
          and first.guid not in second.types and second.guid not in first.types,
          f'Factory Door lever GUIDs={first_lever}/{second_lever}, other Character visible='
          f'{second.guid in first.types}/{first.guid in second.types}')
    first.approach(first_lever)
    before = first.fields[first_lever].get(14), second.fields[second_lever].get(14)
    first.send(0xb1, pack('<Q', first_lever))
    first.collect()
    second.collect()
    after = first.fields[first_lever].get(14), second.fields[second_lever].get(14)
    check(after[0] != before[0] and before[1] == after[1] == 1,
          f'CMSG_GAMEOBJ_USE lever states before={before} after={after}')
    return (f'different lever GUIDs, state {before[0]} to {after[0]} in the first Instance, '
            f'{after[1]} in the second')


def exit_deadmines(player):
    if math.dist(player.point, DEADMINES_EXIT) > 40:
        nearest = min(range(len(FACTORY_APPROACH)),
                      key=lambda index: math.dist(player.point, FACTORY_APPROACH[index]))
        protected_walk((player,), FACTORY_APPROACH[:nearest + 1][::-1])
    return portal(player, 119, DEADMINES_EXIT, 0)


def run(walk):
    check(len(walk.clients) == 2, 'travel_death requires two dedicated test Accounts')
    player, observer = walk.clients
    names = os.environ.get('WALK_TRAVEL_CHARACTERS', '').split(',')
    step = walk.step
    home = None
    flight_balance = flight_start = None
    ready_at = None

    def living_needs(*needs):
        if player.guid in player.fields and (not player.me.get(22) or player.me.get(190, 0) & GHOST):
            for name in reversed(walk.results):
                if walk.results[name] == 'fail':
                    return [*needs, name]
        return list(needs)

    def primary():
        check(len(names) == 2 and all(names), 'set WALK_TRAVEL_CHARACTERS to two fresh GM fixtures')
        return enter(player, names[0])

    def provisions():
        player.chat('.level 11')
        player.chat('.money 1000')
        check(player.me.get(34) == 11 and player.me.get(1176) == 1000,
              f'level={player.me.get(34)}, copper={player.me.get(1176, 0)}')
        return 'level 11, 1000 copper'

    def goldshire():
        stage(player, 'goldshire', 0, (-9339.46, 171.41, 61.56))
        walk_points(player, [(-9365, 147, 62), (-9431, 100, 58), (-9447, 56, 56),
                             (-9457, 24, 57), GOLDSHIRE_INN])
        return f'walked to the Goldshire inn at {player.point}'

    def set_home():
        nonlocal home
        home = bind(player)
        return f'SMSG_BINDPOINTUPDATE and SMSG_PLAYERBOUND map={home[0]}, area={home[1]}, xyz={home[2]}'

    def sentinel_hill(client):
        return stage(client, 'sentinel_hill', 0, (-10650, 1180, 34))

    def stormwind():
        stage(player, 'stormwind', 0, (-9115, 423, 96))
        walk_points(player, [(-9087, 413, 92), (-9018, 448, 93), (-8975, 482, 96),
                             (-8941, 510, 96), (-8904, 518, 97), (-8875, 530, 105),
                             (-8849, 500, 110)])
        return f'reached the Stormwind gryphon roost at {player.point}'

    def outbound():
        balance, _ = fly(player, DUNGAR, STORMWIND, SENTINEL_HILL)
        return land(player, WESTFALL_LANDING, balance)

    def cut_flight():
        nonlocal flight_balance, flight_start
        flight_balance, (flight_start, duration) = fly(player, THOR, SENTINEL_HILL, STORMWIND)
        time.sleep(min(4, duration / 4000))
        player.collect()
        check(player.me.get(133, 0) and player.me.get(1176, 0) == flight_balance,
              'return flight did not stay active with a single fare debit')
        player.close()
        return f'connection closed during a {duration} ms taxi spline, balance={flight_balance}'

    def resume_flight():
        login = enter(player, names[0])
        origin, duration = taxi_spline(player)
        check(player.me.get(133, 0) and player.map == 0
              and math.dist(origin, flight_start) > 30
              and math.dist(origin, STORMWIND_LANDING) > 30
              and math.dist(origin, player.point) < 20,
              f'in-flight login position and resumed spline disagree, {login}, spline origin={origin}')
        return f'{login}, resumed spline {duration} ms, ' + land(player, STORMWIND_LANDING, flight_balance)

    def westfall_roost():
        sentinel_hill(player)
        walk_points(player, [(-10654, 1138, 32), (-10662, 1082, 33), (-10639, 1047, 34)])
        return "walked from Sentinel Hill to Thor's gryphon roost"

    def hearth_origin():
        if player.map != home[0] or math.dist(player.point, home[2]) > 50:
            return f'Character is away from the hearth bind at {player.point}'
        return sentinel_hill(player)

    def death_setup():
        sentinel_hill(player)
        sentinel_hill(observer)
        observer.move(WESTFALL_GRAVEYARD)
        observer.collect()
        return 'both Characters in Westfall, living observer at Sentinel Hill graveyard'

    def released():
        nonlocal ready_at
        ready_at = release(player)
        return f'ghost at {player.point}, reclaim delay {u32(player.packets(0x269)[0])} ms'

    def hidden():
        observer.collect()
        check(observer.me.get(22, 0) > 0 and math.dist(observer.point, player.point) < 10,
              'living observer must be within sight of the ghost')
        removed = any(op == 0xaa and body == pack('<Q', player.guid)
                      or op == 0xa9 and any(guid == player.guid and fields is None
                                            for guid, _, _, fields in updates(body))
                      for op, body in observer.events)
        check(player.guid not in observer.types and removed,
              f'ghost remains in living observer view={player.guid in observer.types}')
        return 'nearby living observer lost the Character after release'

    def factory_approach():
        protected_walk((player, observer), FACTORY_APPROACH)
        return 'both living Characters reached the Factory Door lever in their Instances'

    step('primary', 'fresh Human warrior enters World', primary)
    step('observer', 'second Human warrior enters World', lambda: enter(observer, names[1]),
         needs=['primary'])
    step('provisions', 'level 11 and 1000 copper for the walk', provisions, needs=['primary'], assisted=True)
    step('goldshire_inn', 'walk from Goldshire graveyard to Farley', goldshire,
         needs=['primary'], timeout=65, assisted=True)
    step('bind', 'confirm Farley as innkeeper and receive the local bind point',
         set_home, needs=['goldshire_inn'])
    step('chest', 'Water Barrel or Food Crate opens a loot window', lambda: chest(player),
         needs=['goldshire_inn'], timeout=280, assisted=True)
    step('westfall_roost', 'walk from Sentinel Hill to Thor',
         westfall_roost, needs=living_needs('primary'), timeout=45, assisted=True)
    step('learn_westfall', 'learn flight node 4 from Thor',
         lambda: learn_taxi(player, THOR, SENTINEL_HILL), needs=['westfall_roost'], timeout=45)
    step('stormwind_roost', 'walk from Stormwind gates to the flight master', stormwind,
         needs=living_needs('primary'), timeout=85, assisted=True)
    step('learn_stormwind', 'learn the Stormwind flight node',
         lambda: learn_taxi(player, DUNGAR, STORMWIND), needs=['stormwind_roost'], timeout=35)
    step('taxi_arrival', 'land at Sentinel Hill with one 110 copper fare charged',
         outbound, needs=['learn_westfall', 'learn_stormwind', 'provisions'], timeout=135)
    step('taxi_disconnect', 'close socket during the paid return flight',
         cut_flight, needs=['taxi_arrival'], timeout=45)
    step('taxi_resume', 'reconnect in flight, finish in Stormwind with the same balance',
         resume_flight, needs=['taxi_disconnect'], timeout=135)
    step('hearth_origin', 'start the Hearthstone test outside the bind area', hearth_origin,
         needs=living_needs('bind'))
    step('hearth', 'land at the bind point and receive a cooldown refusal on reuse',
         lambda: take_hearth(player, home), needs=['hearth_origin'], timeout=22)
    step('death_setup', 'put both Characters near the Westfall graveyard', death_setup,
         needs=living_needs('observer', 'provisions'), timeout=40, assisted=True)
    step('die', 'fall to a Young Goretusk near Sentinel Hill',
         lambda: die(player, observer), needs=['death_setup'], timeout=105)
    step('release', 'ghost transferred to Sentinel Hill graveyard with reclaim timer',
         released, needs=['die'])
    step('ghost_visibility', 'nearby living Character loses sight of the released ghost',
         hidden, needs=['release'])
    step('reclaim', 'walk to the corpse marker, wait the delay, resurrect at the corpse',
         lambda: reclaim(player, ready_at), needs=['release'], timeout=100)
    step('die_again', 'die a second time to a Young Goretusk',
         lambda: die(player), needs=['reclaim'], timeout=105)
    step('release_again', 'return to Sentinel Hill graveyard as a ghost',
         released, needs=['die_again'])
    step('spirit_healer', 'resurrect with sickness and lose 25% of Item maximum durability',
         lambda: spirit_healer(player), needs=['release_again'])
    step('deadmines_mouth', 'walk from the Westfall coast to the Deadmines portal',
         lambda: deadmines_mouth(player), needs=living_needs('provisions'), timeout=130, assisted=True)
    step('deadmines_enter', 'entrance trigger transfers the Character to map 36',
         lambda: portal(player, 78, DEADMINES_ENTRANCE, 36), needs=['deadmines_mouth'])
    step('second_instance_mouth', 'walk the observer to the Deadmines portal',
         lambda: deadmines_mouth(observer), needs=['deadmines_enter', 'observer'], timeout=135, assisted=True)
    step('second_instance', 'ungrouped observer enters the Deadmines',
         lambda: portal(observer, 78, DEADMINES_ENTRANCE, 36), needs=['second_instance_mouth'])
    step('factory_approach', 'walk both Characters to the Factory Door lever',
         factory_approach, needs=['second_instance'], timeout=100, assisted=True)
    step('instance_objects', 'use the Factory Door lever in one Instance, other copy stays closed',
         lambda: factory_levers(player, observer), needs=['factory_approach'])
    step('deadmines_exit', 'exit trigger returns the Character to Westfall',
         lambda: exit_deadmines(player), needs=['deadmines_enter'], timeout=65)

    step('orc', 'Orc warrior starts in Durotar', lambda: create_orc(observer), needs=['observer'])
    step('zeppelin_tower', 'walk to the Zeppelin tower outside Orgrimmar',
         lambda: zeppelin_tower(observer), needs=['orc'], timeout=480, assisted=True)
    step('zeppelin', 'board at Orgrimmar, cross to Eastern Kingdoms and disembark in Tirisfal',
         lambda: ride_zeppelin(observer), needs=['zeppelin_tower'], timeout=600)
    step('undercity_lift', 'board the upper elevator and be carried to the lower landing',
         lambda: ride_lift(observer), needs=['zeppelin'], timeout=190, assisted=True)


ZEPPELIN = (0x1fc0 << 48) | 164871
ORGRIMMAR_DOCK = (1318.11, -4658.05, 53.63)
TIRISFAL_DOCK = (2062.38, 293.00, 96.74)
ZEPPELIN_DECK_OFFSET = (0, 0, -18.23, 0)
LIFT_UPPER = (1544.24, 240.77, 55.72)
LIFT_LOWER = (1544.24, 240.77, -40.78)


def create_orc(player):
    player.logon()
    player.create(race=2)
    result = player.enter()
    check(player.map == 1 and player.nearest(3143), 'Gornek is missing in the Valley of Trials')
    return result


def zeppelin_tower(player):
    player.chat('.level 20', language=1)
    check(player.me.get(34) == 20, 'level 20 needed for safe fixture approach')
    # Valley of Trials road, Razor Hill, then the tower ramp from the south.
    walk_points(player, [(-534, -4200, 42), (-406, -4125, 51), (-246, -4270, 60),
                         (-115, -4330, 66), (3, -4387, 67), (100, -4509, 44),
                         (183, -4674, 17), (283, -4740, 13), (420, -4717, 16),
                         (605, -4663, 15), (792, -4570, 18), (983, -4489, 10),
                         (1140, -4478, 15), (1247, -4568, 20), (1314, -4654, 29),
                         (1351, -4669, 33), (1375, -4652, 44), (1354, -4643, 53.63),
                         (1328, -4655, 53.63)])
    map_id, actual = reported_position(player)
    check(player.me.get(22, 0) and map_id == 1 and math.dist(actual, ORGRIMMAR_DOCK) < 15,
          f'Orgrimmar platform expected a living Character, Realm map={map_id} xyz={actual}')
    return f'Orgrimmar Zeppelin platform at {actual}'


def transport_clock(player, guid, arrivals=None):
    player.pending = f'transport CREATE and clock for {guid:#x}'
    packets = player.events
    while True:
        creates = creates_for(packets, guid)
        if creates:
            index, block = creates[-1]
            movement = 3 + block[1].bit_count()
            check(block[movement] & 0x52 == 0x52, 'transport CREATE has no animation clock')
            now = time.monotonic()
            received = arrivals.get(packets[index][1], now) if arrivals else now
            player.pending = None
            return received, u32(block, movement + 21)
        time.sleep(0.25)
        packets = player.collect()


def await_dock(player, clock, period, start, end):
    sampled_at, progress = clock
    phase = (progress / 1000 + time.monotonic() - sampled_at) % period
    if not start <= phase <= end:
        deadline = time.monotonic() + (start - phase) % period
        while (remaining := deadline - time.monotonic()) > 5:
            time.sleep(min(remaining - 5, 1))
            player.collect()
        time.sleep(max(0, deadline - time.monotonic()))


def transport_heartbeat(player, guid, point, offset=(0, 0, 0, 0)):
    player.send(0xee, pack('<II4fQ4fI', 0x02000000, int(time.monotonic() * 1000) & 0xffffffff,
                          *point, 0, guid, *offset, 0))
    return player.collect()


def ride_zeppelin(player):
    # Reconnect at the platform for a fresh clock sample from the Transport CREATE.
    player.close()
    enter(player, player.name, race=2)
    check(player.map == 1 and math.dist(player.point, ORGRIMMAR_DOCK) < 15,
          f'platform reconnect returned map={player.map} position={player.point}')
    clock = transport_clock(player, ZEPPELIN)
    # Build 5875 TaxiPath 302 stops at Orgrimmar near phase 50s and at Tirisfal near 241s.
    await_dock(player, clock, 356.284, 55, 102)
    transport_heartbeat(player, ZEPPELIN, ORGRIMMAR_DOCK, ZEPPELIN_DECK_OFFSET)
    player.send(0x2ce, pack('<QI', player.guid, 30))
    boarded = player.collect()
    check(ZEPPELIN in out_of_range(boarded) and creates_for(boarded, ZEPPELIN),
          'CMSG_MOVE_TIME_SKIPPED did not refresh the Zeppelin after boarding')
    player.pending = 'SMSG_NEW_WORLD for the Zeppelin crossing'
    while True:
        packets = player.collect()
        if any(op == 0x3e for op, _ in packets):
            break
        time.sleep(0.25)
    player.pending = None
    check((0x3f, pack('<III', 0, 164871, 1)) in packets
          and (0x3e, pack('<I4f', 0, *ZEPPELIN_DECK_OFFSET)) in packets,
          'expected a transport-relative NEW_WORLD and matching TRANSFER_PENDING for map 0')
    arrived = creates_for(packets, player.guid)
    check(arrived and creates_for(packets, ZEPPELIN), 'arrival missing Character or Zeppelin CREATE')
    _, block = arrived[-1]
    movement = 4 + block[1].bit_count()
    check(u32(block, movement) & 0x02000000 and unpack_from('<Q', block, movement + 24)[0] == ZEPPELIN,
          'destination Character CREATE did not retain the Zeppelin passenger offset')
    player.map = 0
    await_dock(player, transport_clock(player, ZEPPELIN), 356.284, 246, 290)
    player.point = TIRISFAL_DOCK
    player.move((2066, 288, 97.11))
    return 'map 1 to 0 with matching Transport GUID in the destination Character CREATE'


def reported_position(player, language=1):
    for body in player.chat('.gps', language=language):
        match = re.search(rb'Position: map (\d+) \| x (-?[\d.]+) y (-?[\d.]+) z (-?[\d.]+)', body)
        if match:
            return int(match[1]), tuple(float(value) for value in match.groups()[1:])
    raise ValueError('no position returned by .gps')


def ride_lift(player):
    walk_points(player, [(2070, 282, 97.11), (2085, 281, 89), (2080, 273, 76),
                         (2070, 272, 61), (2039, 285, 56), (1991, 272, 51),
                         (1949, 242, 54), (1851, 238, 60), (1776, 239, 60),
                         (1688, 240, 56), (1601, 240, 55.4), (1554, 240.77, 55.72)])
    return enter_and_descend_lift(player)


def enter_and_descend_lift(player):
    player.logon()
    read = player.world.read
    arrivals = {}

    def read_at_arrival(*args, **kwargs):
        op, body = read(*args, **kwargs)
        if op == 0xa9:
            arrivals[body] = time.monotonic()
        return op, body

    # A busy Realm can send the lift CREATE several seconds before the PONG fence.
    player.world.read = read_at_arrival
    try:
        player.enter()
    finally:
        player.world.read = read
    check(player.map == 0 and math.dist(player.point, LIFT_UPPER) < 15,
          f'upper lift landing reconnect returned map={player.map}, xyz={player.point}')
    return descend_lift(player, arrivals)


def wait_for_lift_floor(player, floor):
    deadline = time.monotonic() + 34
    while True:
        map_id, actual = reported_position(player)
        check(player.me.get(22, 0) and not player.me.get(190, 0) & GHOST and map_id == 0,
              f'after boarding the Realm reports map={map_id}, xyz={actual}, health={player.me.get(22)}')
        if math.dist(actual, floor) < 3:
            return actual
        check(time.monotonic() < deadline, f'elevator did not carry passenger to {floor}, last xyz={actual}')
        time.sleep(0.35)


def descend_lift(player, arrivals):
    lift = gameobject(player, 20655)
    check(lift is not None, 'Undercity elevator entry 20655 missing near upper landing')
    # Entry 20655 reaches its upper landing at 7000 ms and descends at 11833 ms.
    await_dock(player, transport_clock(player, lift, arrivals), 16.667, 7.5, 10.0)
    transport_heartbeat(player, lift, LIFT_UPPER)
    actual = wait_for_lift_floor(player, LIFT_LOWER)
    player.point = actual
    player.move((1532, 240.77, -40.78))
    return f'Undercity elevator carried stationary passenger from z={LIFT_UPPER[2]} to z={actual[2]}'
