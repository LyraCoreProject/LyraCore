"""Sweep right-click replies at landmarks on an imported debug Realm.

Set WALK_REALM_DIR to the local Release directory and WALK_OBJECT_USE_OPERATOR_URL
to its loopback /v1/database/<shard> endpoint. The Operator stages the Character
and checks walking segments against the imported floor and collision geometry.
"""

from dataclasses import dataclass
import json
import math
import os
import re
from pathlib import Path
from struct import pack, unpack_from
import time
from urllib.parse import urlsplit
from urllib.request import Request, urlopen

from headless import packed_guid
from walk_client import check, operator_command
from walk_wire import opcode, u32, updates

EXCLUSIVE = 'Opens or consumes shared outdoor doors, traps and containers.'


SPOTS = (
    ('northshire', 0, (-8949.95, -132.493, 83.5312)),
    ('goldshire', 0, (-9339.4561, 171.4084, 61.5618)),
    ('stormwind', 0, (-9115, 423, 96)),
    ('coldridge', 0, (-6240.32, 331.033, 382.758)),
    ('kharanos', 0, (-5680.0444, -518.9205, 396.2743)),
    ('ironforge', 0, (-5049.4502, -809.6970, 495.1270)),
    ('sentinel_hill', 0, (-10650, 1180, 34)),
    ('westfall_coast', 0, (-11390, 1590, 6)),
    ('shadowglen', 1, (10311.3, 831.463, 1326.41)),
    ('dolanaar', 1, (9701.2549, 945.6204, 1291.3551)),
    ('darnassus', 1, (10054.2998, 2117.1201, 1329.63)),
    ('valley_of_trials', 1, (-618.518, -4251.67, 38.718)),
)

KINDS = {0: 'door', 1: 'button', 2: 'questgiver', 3: 'container', 7: 'chair',
         9: 'text', 10: 'goober', 13: 'camera', 19: 'mailbox', 20: 'auction_house'}
EXPECTED = {
    0: 'door pose changes and resets',
    1: 'button or lever pose changes and resets',
    2: 'quest list or quest details',
    3: 'loot window opens and releases without taking loot',
    7: 'Character snaps to a seat, sits, then stands',
    9: 'page text opens',
    10: 'dialog, page or activation reply',
    13: 'cinematic starts',
    19: 'mail list arrives',
    20: 'auction house opens',
}
GO_STATE, GO_FLAGS, GO_FACING, GO_TYPE = 14, 9, 18, 21
NO_INTERACT, LOCKED, IN_USE = 0x10, 0x02, 0x01
STAND_STATE = 138
OPENING_SPELLS = {5: 3365, 10: 6247, 12: 6477, 13: 22810, 17: 21651}
USE = 0xb1


@dataclass(frozen=True)
class Object:
    guid: int
    entry: int
    kind: int
    point: tuple
    facing: float
    flags: int


def visible_objects(player, anchor, radius):
    return [
        Object(guid, fields[3], fields.get(GO_TYPE, 0) & 0xff, player.points[guid],
               unpack_from('<f', pack('<I', fields.get(GO_FACING, 0)))[0],
               fields.get(GO_FLAGS, 0))
        for guid, fields in player.fields.items()
        if player.types.get(guid) == 5 and guid in player.points
        and math.dist(anchor, player.points[guid]) <= radius
        and fields.get(GO_TYPE, 0) in KINDS and not fields.get(GO_FLAGS, 0) & NO_INTERACT
    ]


def transfer(player, packets):
    arrivals = []
    for op, body in packets:
        if op == 0xc7 and packed_guid(body) == player.guid:
            offset = 1 + body[0].bit_count()
            player.point = unpack_from('<3f', body, offset + 12)
        elif op == 0x3e:
            player.map, *position = unpack_from('<I3f', body)
            player.point = tuple(position)
        else:
            continue
        arrivals.append((player.map, player.point))
    return arrivals


def stage(player, name, map_id, point, operator=None):
    start = len(player.events)
    if operator is None:
        player.chat(f'.tele {name}')
    else:
        call(operator, 'debug_teleport', [player.guid, map_id, *point, 0])
        player.collect()
    arrivals = transfer(player, player.events[start:])
    check(arrivals and player.map == map_id and math.dist(player.point, point) < 3,
          f'{name} expected map={map_id} at {point}, teleports={arrivals}')
    return f'map={map_id}, arrived at {rounded(player.point)}'


def rounded(point):
    return tuple(round(value, 3) for value in point)


def operator_api():
    base = os.environ.get('WALK_OBJECT_USE_OPERATOR_URL')
    check(base, 'set WALK_OBJECT_USE_OPERATOR_URL to the local Realm database endpoint')
    address = urlsplit(base)
    check(address.scheme == 'http' and address.hostname in ('127.0.0.1', '::1'),
          'WALK_OBJECT_USE_OPERATOR_URL must be a loopback Realm database endpoint')
    token = (Path(os.environ['WALK_REALM_DIR']).expanduser() /
             '.lyracore/native-owner-token').read_text().strip()

    def request(endpoint, body=None, content_type='application/json'):
        req = Request(f'{base.rstrip("/")}/{endpoint}', body,
                      {'Authorization': f'Bearer {token}', 'Content-Type': content_type})
        with urlopen(req, timeout=5) as reply:
            return reply.read()

    return request


# Each point is a room or a stretch of road. The radius is a survey boundary,
# with separate stops for different floors of the same building.
ROOMS = (
    ('northshire_abbey', 0, (-8914, -175, 81.93), 14),
    ('goldshire_inn', 0, (-9462.66, 16.19, 57.05), 11),
    ('goldshire_inn_upstairs', 0, (-9462, 17, 63.82), 7),
    ('goldshire_inn_upstairs_back', 0, (-9457.4, 26.2, 63.82), 6),
    ('stormwind_trade', 0, (-8879, 650, 96), 10),
    ('stormwind_inn', 0, (-8885, 616, 95.3), 9),
    ('stormwind_officers_hall', 0, (-8764, 403, 104.16), 6),
    ('coldridge_camp', 0, (-6112, 392, 395.54), 13),
    ('kharanos_inn', 0, (-5604, -545, 392.45), 7),
    ('kharanos_road', 0, (-5606, -513, 401.57), 8),
    ('ironforge_commons', 0, (-4912, -975, 501.45), 12),
    ('ironforge_auction_floor', 0, (-4963.19, -904.62, 505.17), 9),
    ('quarry_gate', 0, (-6756.23, -1164.8, 187.11), 7),
    ('loch_modan_lever', 0, (-6041, -2487.8, 311.57), 8),
    ('dun_morogh_lever', 0, (-6349, -2081, 244), 8),
    ('scarlet_armory_entry', 0, (2887, -827, 160.3), 9),
    ('scarlet_chapel', 189, (1072.2, 1404.25, 30.57), 6),
    ('lakeshire_notice', 0, (-9244, -2212, 67.65), 8),
    ('dolanaar_inn', 1, (9805, 970, 1308.8), 11),
    ('darnassus_bank', 1, (9940, 2496, 1317.7), 11),
    ('razor_hill_inn', 1, (323.7, -4704.7, 15.3), 10),
    ('orgrimmar_bank', 1, (1613, -4394, 10.15), 9),
    ('thunder_bluff_bank', 1, (-1262, 48, 127.5), 10),
    ('undercity_bank', 0, (1634, 221, -43.1), 11),
)


def call(operator, reducer, args):
    return operator(f'call/{reducer}', json.dumps(args).encode())


def probe(operator, reducer, args, position_count):
    call(operator, reducer, args)
    for _ in range(3):
        for line in reversed(operator('logs?num_lines=100').splitlines()):
            record = json.loads(line)
            if record.get('function') not in (reducer, reducer + '_instance'):
                continue
            message = record.get('message', '')
            coordinates = re.findall(r'[-+]?\d+(?:\.\d+)?', message.split(' map ')[0])
            if (f' map {args[0]} ' in message and 'vmap_enabled=true' in message
                    and (position_count != 2 or abs(float(message.split('probe_z=')[1].split(':')[0])
                                                    - args[3]) < 0.006)
                    and len(coordinates) == position_count
                    and all(abs(float(a) - b) <= 0.051 for a, b in zip(coordinates, args[1:]))):
                return message
        time.sleep(0.1)
    raise ValueError(f'no enabled collision probe for {reducer} at {args}')


def floor_at(operator, map_id, point):
    x, y, z = point
    reply = probe(operator, 'debug_floor_probe', [map_id, x, y, z], 2)
    match = re.search(r'snap_z=(-?\d+\.\d+)', reply)
    check(match, f'no floor height in {reply}')
    return x, y, float(match[1])


def clear_leg(operator, map_id, start, end):
    if math.dist(start, end) < 0.1:
        return True
    if abs(start[2] - end[2]) > 1.5:
        return False
    a = (*start[:2], start[2] + 1.2)
    b = (*end[:2], end[2] + 1.2)
    reply = probe(operator, 'debug_vmap_ray', [map_id, *a, *b], 6)
    return reply.endswith('collision=None')


def approach(player, operator, anchor, obj):
    if player.map == 189 and obj.entry == 104589:
        # The chapel lever faces a stair riser. Approach from the landing beside it.
        point = (1072.76, 1404.74, 30.29)
        check(clear_leg(operator, player.map, player.point, point), 'chapel landing is blocked')
        return move_to(player, point)
    x, y, z = obj.point
    for distance in (1.7, 2.5, 1.1, 3.3):
        for offset in (0, 0.55, -0.55, 1.1, -1.1):
            angle = obj.facing + offset
            point = floor_at(operator, player.map,
                             (x + distance * math.cos(angle), y + distance * math.sin(angle),
                              min(anchor[2], z) - 0.5))
            if math.dist(point, obj.point) > 4.5 or abs(point[2] - anchor[2]) > 1.5:
                continue
            if clear_leg(operator, player.map, player.point, point):
                return move_to(player, point)
            if (clear_leg(operator, player.map, anchor, point)
                    and clear_leg(operator, player.map, player.point, anchor)):
                move_to(player, anchor)
                return move_to(player, point)
    raise ValueError('approach blocked by geometry; use request was not sent')


def move_to(player, point):
    if math.dist(player.point, point) > 0.05:
        start = len(player.events)
        player.move(point)
        transfer(player, player.events[start:])
    check(math.dist(player.point, point) < 0.35,
          f'movement corrected away from {rounded(point)}')


def template(player, obj, cache):
    if obj.entry not in cache:
        body = player.request(0x5e, pack('<IQ', obj.entry, obj.guid), 0x5f, pack('<I', obj.entry))
        end = 12
        name = body[end:body.index(0, end)].decode(errors='replace')
        for _ in range(5):
            end = body.index(0, end) + 1
        cache[obj.entry] = name, unpack_from('<24I', body, end)
    return cache[obj.entry]


def opening_spell(lock, locks):
    return next((OPENING_SPELLS[prop] for kind, prop in locks.get(lock, ())
                 if kind == 3 and prop in OPENING_SPELLS), None)


def available(player, obj, data, locks):
    if obj.flags & IN_USE:
        return False
    if obj.kind == 2:
        target = pack('<Q', obj.guid)
        player.send(0x182, target)
        return any(op == 0x183 and body.startswith(target) and u32(body, 8) > 1
                   for op, body in player.collect())
    if obj.kind == 3:
        return (not obj.flags & LOCKED and
                (opening_spell(data[0], locks) is not None or (data[0] == 0 and data[1] != 0)))
    if obj.kind in (0, 1):
        # A door or button with no auto-close cannot be restored by a player.
        return bool(data[2] >> 16) and not obj.flags & LOCKED
    if obj.kind == 9:
        return bool(data[0])
    if obj.kind == 10:
        return bool(data[7] or data[19]) or not (data[1] or data[5])
    if obj.kind == 13:
        return bool(data[1])
    return True


def observe_until(player, matches, seconds=2):
    started = time.monotonic()
    while True:
        player.collect()
        if matches() or time.monotonic() - started >= seconds:
            return
        time.sleep(0.1)


def reply_summary(packets, guid):
    named = {0x130: 'SMSG_CAST_RESULT', 0x160: 'SMSG_LOOT_RESPONSE',
             0x23b: 'SMSG_MAIL_LIST_RESULT', 0x255: 'MSG_AUCTION_HELLO',
             0x1df: 'SMSG_GAMEOBJECT_PAGETEXT', 0x29d: 'SMSG_STANDSTATE_UPDATE'}
    parts = []
    for op, body in packets:
        if op == 0xa9:
            for target, _, _, fields in updates(body):
                if target == guid and fields and GO_STATE in fields:
                    parts.append(f'GAMEOBJECT_STATE={fields[GO_STATE]}')
        elif op == 0x96 and body[:1] == b'\x0a':
            parts.append(f'SMSG_MESSAGECHAT {body.rstrip(bytes(1)).split(bytes(1))[-1].decode(errors="replace")}')
        elif op in (*named, 0x17d, 0x185, 0x188, 0xb3):
            parts.append(f'{named.get(op, opcode(op))}={body[:24].hex()}')
    return ', '.join(dict.fromkeys(parts)) or 'no interaction reply'


def use(player, obj, data, locks):
    target = pack('<Q', obj.guid)
    start = len(player.events)

    def packets():
        return player.events[start:]

    def reply(*ops, prefix=target):
        return next((body for op, body in packets() if op in ops and body.startswith(prefix)), None)

    def state():
        return player.fields.get(obj.guid, {}).get(GO_STATE)

    before = state()
    player.send(0x23a if obj.kind == 19 else USE, target)
    if obj.kind == 3:
        raw = bytes(byte for byte in target if byte)
        mask = sum(1 << i for i, byte in enumerate(target) if byte)
        spell = opening_spell(data[0], locks)
        if spell is not None:
            player.send(0x12e, pack('<IHB', spell, 0x0800, mask) + raw)
        observe_until(player, lambda: reply(0x160) is not None
                      or any(op == 0x130 and len(body) > 5 and u32(body) == spell
                             for op, body in packets()), seconds=9)
        loot = reply(0x160)
        if loot and len(loot) >= 9 and loot[8]:
            player.release(obj.guid)
            check(len(loot) >= 14, f'truncated loot window {loot.hex()}')
            return
        raise ValueError(reply_summary(packets(), obj.guid))

    player.collect()
    if obj.kind == 7:
        arrivals = transfer(player, packets())
        sat = player.me.get(STAND_STATE, 0) & 0xff
        if 4 <= sat <= 6:
            player.send(0x101, pack('<I', 0))
            player.collect()
        seat = arrivals[-1][1] if arrivals else None
        check(sat == 4 + min(data[1], 2) and seat and math.dist(seat, obj.point) <=
              (0.15 if data[0] <= 1 else data[0] * 2),
              f'stand state={sat}, seat teleports={arrivals}, {reply_summary(packets(), obj.guid)}')
        check(player.me.get(STAND_STATE, 0) & 0xff == 0, 'server did not return to standing')
        return
    if obj.kind in (0, 1):
        observe_until(player, lambda: state() != before)
        check(state() is not None and state() != before, reply_summary(packets(), obj.guid))
        observe_until(player, lambda: state() == before, seconds=(data[2] >> 16) + 3)
        check(state() == before, f'original state {before} did not reset, {reply_summary(packets(), obj.guid)}')
        return
    if obj.kind == 10 and not (data[7] or data[19]):
        check(state() != before or reply(0xb3) is not None, reply_summary(packets(), obj.guid))
        return
    if obj.kind == 2:
        menu = reply(0x17d)
        embedded_quests = False
        if menu:
            offset = 16
            for _ in range(u32(menu, 12)):
                offset = menu.index(0, offset + 6) + 1
            embedded_quests = u32(menu, offset) > 0
        check(reply(0x185, 0x188) or embedded_quests, reply_summary(packets(), obj.guid))
        return
    expected = {9: (0x1df,), 10: (0x1df, 0x17d),
                13: (0xfa,), 19: (0x23b,), 20: (0x255,)}[obj.kind]
    prefix = b'' if obj.kind in (13, 19) else target
    check(reply(*expected, prefix=prefix), reply_summary(packets(), obj.guid))


def sweep(player, operator, anchor, objects, locks):
    pending = list(objects)
    failures = []
    used = 0
    while pending:
        obj, name, data = min(pending, key=lambda row: (math.dist(player.point, row[0].point), row[0].guid))
        pending.remove((obj, name, data))
        stand = None
        try:
            approach(player, operator, anchor, obj)
            stand = player.point
            use(player, obj, data, locks)
            used += 1
        except (ValueError, TimeoutError) as error:
            failures.append(f'entry={obj.entry} name={name!r} guid={obj.guid:#018x} '
                            f'object={rounded(obj.point)} stand={rounded(stand or player.point)} '
                            f'reply={error}')
    summary = f'used={used}, refused={len(failures)}'
    check(not failures, summary + '\n' + '\n'.join(failures))
    return summary


def run(walk):
    player = walk.player

    def grant():
        operator_command('WALK_REALM_DIR', 'character', 'gm', player.name, 'true')
        return 'GM teleport permission granted'

    def revoke():
        operator_command('WALK_REALM_DIR', 'character', 'gm', player.name, 'false')
        return 'GM teleport permission revoked'

    walk.step('list', 'Realm listed', player.logon)
    walk.step('create', 'new Character', player.create, needs=['list'])
    cache = {}
    seen = set()
    operator = operator_api()
    locks = {}
    rows = json.loads(operator('sql', b'SELECT * FROM game_lock', 'text/plain'))[0]['rows']
    for _, lock, _, kind, prop, _ in rows:
        locks.setdefault(lock, []).append((kind, prop))

    def visit(name, map_id, point, radius, needs, exact=False):
        stage_step = name + '_arrive'
        survey_step = name + '_survey'
        groups = {}
        anchor = point

        def survey():
            nonlocal anchor
            player.collect()
            anchor = floor_at(operator, map_id, (*player.point[:2], player.point[2] - 0.5))
            items = visible_objects(player, anchor, radius)
            for obj in sorted(items, key=lambda obj: obj.guid):
                key = (map_id, obj.guid)
                if key in seen or abs(obj.point[2] - anchor[2]) > 2.5:
                    continue
                label, data = template(player, obj, cache)
                if available(player, obj, data, locks):
                    groups.setdefault(obj.kind, []).append((obj, label, data))
                    seen.add(key)
            return ', '.join(f'{KINDS[kind]}={len(rows)}' for kind, rows in sorted(groups.items())) or 'no eligible objects'

        walk.step(stage_step, 'Character arrives at the survey area',
                  lambda: stage(player, name, map_id, point, operator if exact else None),
                  needs=needs, assisted=True)
        walk.step(survey_step, 'enumerate usable objects on this floor', survey,
                  needs=[stage_step], assisted=True)
        for kind, objects in sorted(groups.items()):
            walk.step(f'{name}_{KINDS[kind]}', f'{len(objects)} objects each: {EXPECTED[kind]}',
                      lambda: sweep(player, operator, anchor, objects, locks),
                      needs=[survey_step], timeout=max(30, 25 * len(objects)), assisted=True)

    def level():
        player.chat('.level 60')
        check(player.me.get(34) == 60, f'level={player.me.get(34)}')
        return 'level 60'

    def damage_protection(enabled):
        player.chat('.god on' if enabled else '.god off')
        check(bool(player.me.get(190, 0) & 8) == enabled, 'damage protection toggle did not apply')
        return 'damage protection on' if enabled else 'damage protection off'

    walk.step('gm_grant', 'grant named teleports', grant, needs=['create'], assisted=True)
    try:
        walk.step('enter', 'Character enters the world', player.enter, needs=['gm_grant'])
        walk.step('level', 'Character survives ordinary wildlife along the route', level,
                  needs=['enter'], assisted=True)
        for name, map_id, point in SPOTS:
            visit(name, map_id, point, 24 if name == 'sentinel_hill' else 18, ['level'])
        walk.step('container_protection', 'prevent unrelated NPC damage during Opening casts',
                  lambda: damage_protection(True), needs=['level'], assisted=True)
        try:
            visit('westfall_farm', 0, (-11329, 1568, 26.4), 10, ['container_protection'], exact=True)
            visit('razor_hill_supplies', 1, (321, -4766, 11.6), 10, ['container_protection'], exact=True)
        finally:
            walk.step('container_protection_off', 'restore ordinary damage',
                      lambda: damage_protection(False), needs=['container_protection'], assisted=True)
    finally:
        walk.step('gm_revoke', 'revoke granted GM permission', revoke,
                  needs=['gm_grant'], assisted=True)
    for name, map_id, point, radius in ROOMS:
        visit(name, map_id, point, radius, ['level', 'gm_revoke'], exact=True)
