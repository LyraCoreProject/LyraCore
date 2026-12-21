"""Check that a normal Account cannot do what staff can, on three dedicated Accounts.

The first Account stays normal. The second watches and owns what the first tries to take.
The third is granted GM commands, then loses them.
Set WALK_REALM_DIR to the local Realm directory containing its ./realm wrapper.
"""

import math
import os
from pathlib import Path
import secrets
import socket
from struct import pack, unpack_from
import subprocess
import time
from types import SimpleNamespace

from headless import cast, packed_guid, read_exact, request_header
from walk_client import check
from walk_wire import opcode, u32

DWARF, WARRIOR = 3, 1
VENDOR, GIVER, QUEST = 829, 658, 179  # Adlin Pridedrift, Sten Stoutarm, Dwarven Outfitters
MAILBOX, CHAIRS = 142102, range(111212, 111228)
MARTIN_FURY = 17  # Never obtainable, so only staff may read it.
NO_CHARACTER = 0x7ffffff0
HEALTH, MAX_HEALTH, LEVEL, BYTES_1 = 22, 28, 34, 138
UNIT_FLAGS, IN_COMBAT, AURAS = 46, 0x80000, range(47, 95)
SKILLS = range(718, 1102)  # 128 slots of three words. A relog may reorder them.
FALL_YARDS = 25  # Takes about 20 percent of full health, so three falls in a row are survivable.
PLAYER_FLAGS, GUILD, MONEY = 190, 191, 1176
GM_FLAG = 8
PLACES = {'kharanos': (-5680.04, -518.92, 396.27), 'coldridge': (-6240.32, 331.03, 382.76)}

DENIED = 'permission denied'
UNAVAILABLE = 'This command is not available to you.'
NO_COMMAND = 'There is no such command'
SAY, YELL, WHISPER = 0, 5, 6
ADDON_LANGUAGE = 0xffffffff

# Updates, movement, speech and fights around a Character. Any other packet needs a reason.
AMBIENT = {0xa9, 0xaa, 0xdd, 0x96, 0x103, 0x105, 0x131, 0x132, 0x137, 0x13c, 0x143, 0x144, 0x14a, 0x150,
           0x16b, 0x24c, 0x24e, 0x250, 0x2d2, 0x2f4, *range(0xb5, 0xc4), 0xc9, 0xca, 0xcb, 0xda, 0xdb, 0xee,
           *range(0x2fe, 0x30f)}

# Every privileged command in parse_gm_command, then those native/chat.rs routes itself.
# `.xprate 1` is the default rate: a leak would not disturb the shared Realm.
COMMANDS = {
    'heal': ('.heal', DENIED),  # First, while the wound from staff_arrange is fresh.
    'gm_on': ('.gm on', DENIED), 'gm_off': ('.gm off', DENIED),
    'gm_visible_off': ('.gm visible off', DENIED), 'gm_visible_on': ('.gm visible on', DENIED),
    'god': ('.god', DENIED), 'god_on': ('.god on', DENIED), 'god_off': ('.god off', DENIED),
    'xprate': ('.xprate 1', DENIED), 'level': ('.level 60', DENIED), 'money': ('.money 1000000', DENIED),
    'gps': ('.gps', DENIED), 'pos': ('.pos', DENIED), 'where': ('.where', DENIED),
    'additem': ('.additem 25 5', DENIED),
    'kill_creature': ('.kill', DENIED), 'kill_player': ('.kill', DENIED),
    'goname': ('.goname {other}', UNAVAILABLE), 'whispers': ('.whispers on', UNAVAILABLE),
    'guild_create': ('.guild create {other} "Walk Theft"', DENIED),
    'modify_xprate': ('.modify xprate 5', "You can't set XP rate above 1!"),
}
TOOLS = {'speed': ('.speed 3', DENIED), 'tele': ('.tele kharanos', DENIED)}
# The Alpha Test Tools take names from a fixed outdoor list.
CLOSED_PLACES = ['stockades', 'deadmines', 'onyxia', 'alteracvalley', 'warsong', 'gmisland',
                 '1 16226 16257 13', '{other}']


def words(*values):
    return pack(f'<{len(values)}I', *values)


def cstring(text):
    return text.encode() + b'\0'


# Client requests that only staff tools ever sent. `a` holds this run's own Characters and a creature.
# The first five and the own-GUID services are the ones vMaNGOS answers for staff.
STAFF_REQUESTS = {
    'world_teleport': (0x008, lambda a: pack('<IIffff', 1, 1, 16226, 16257, 13.2, 0)),
    'teleport_to_unit': (0x009, lambda a: cstring(a.name)),
    'move_teleport_cheat': (0x0c6, lambda a: pack('<ffff', a.x + 30, a.y, a.z, 0)),
    'move_set_raw_position': (0x0e1, lambda a: pack('<ffff', a.x + 30, a.y, a.z, 0)),
    'whois': (0x064, lambda a: cstring(a.name)),
    'own_guid_bank': (0x1b7, lambda a: pack('<Q', a.me)),
    'own_guid_bank_slot': (0x1b9, lambda a: pack('<Q', a.me)),
    'own_guid_auction': (0x255, lambda a: pack('<Q', a.me)),
    'own_guid_stable': (0x26f, lambda a: pack('<Q', a.me)),
    'bootme': (0x001, lambda a: b''),
    'dblookup': (0x002, lambda a: cstring(a.name)),
    'query_object_position': (0x004, lambda a: pack('<Q', a.other)),
    'query_object_rotation': (0x006, lambda a: pack('<Q', a.other)),
    'zone_map': (0x00a, lambda a: words(0, 1, 1)),
    'debug_changecellzone': (0x00c, lambda a: words(12)),
    'recharge': (0x00f, lambda a: b''),
    'learn_spell': (0x010, lambda a: words(133)),
    'createmonster': (0x011, lambda a: words(299)),
    'destroymonster': (0x012, lambda a: pack('<Q', a.creature)),
    'createitem': (0x013, lambda a: words(25)),
    'creategameobject': (0x014, lambda a: words(2061)),
    'makemonsterattackguid': (0x016, lambda a: pack('<QQ', a.creature, a.other)),
    'forceaction': (0x018, lambda a: words(1)),
    'forceactiononother': (0x019, lambda a: pack('<QI', a.other, 1)),
    'forceactionshow': (0x01a, lambda a: b''),
    'petgodmode': (0x01c, lambda a: b'\1'),
    'weather_speed_cheat': (0x01f, lambda a: words(10)),
    'undressplayer': (0x020, lambda a: pack('<Q', a.other)),
    'beastmaster': (0x021, lambda a: b'\1'),
    'godmode': (0x022, lambda a: b'\1'),
    'cheat_setmoney': (0x024, lambda a: words(1000000)),
    'level_cheat': (0x025, lambda a: words(60)),
    'pet_level_cheat': (0x026, lambda a: words(60)),
    'set_worldstate': (0x027, lambda a: words(1, 1)),
    'cooldown_cheat': (0x028, lambda a: b''),
    'use_skill_cheat': (0x029, lambda a: words(43, 300)),
    'flag_quest': (0x02a, lambda a: words(QUEST)),
    'flag_quest_finish': (0x02b, lambda a: words(QUEST)),
    'clear_quest': (0x02c, lambda a: words(QUEST)),
    'send_event': (0x02d, lambda a: words(1)),
    'debug_aistate': (0x02e, lambda a: pack('<Q', a.creature)),
    'disable_pvp_cheat': (0x030, lambda a: words(1)),
    'advance_spawn_time': (0x031, lambda a: words(3600)),
    'gametime_set': (0x044, lambda a: words(0)),
    'gamespeed_set': (0x046, lambda a: pack('<f', 10)),
    'servertime': (0x048, lambda a: b''),
    'move_toggle_logging': (0x0c4, lambda a: b''),
    'move_toggle_fall_logging': (0x0c8, lambda a: b''),
    'move_set_run_speed_cheat': (0x0cc, lambda a: pack('<f', 70)),
    'move_set_run_speed': (0x0cd, lambda a: pack('<f', 70)),
    'move_set_run_back_speed_cheat': (0x0ce, lambda a: pack('<f', 70)),
    'move_set_run_back_speed': (0x0cf, lambda a: pack('<f', 70)),
    'move_set_walk_speed_cheat': (0x0d0, lambda a: pack('<f', 70)),
    'move_set_walk_speed': (0x0d1, lambda a: pack('<f', 70)),
    'move_set_swim_speed_cheat': (0x0d2, lambda a: pack('<f', 70)),
    'move_set_swim_speed': (0x0d3, lambda a: pack('<f', 70)),
    'move_set_swim_back_speed_cheat': (0x0d4, lambda a: pack('<f', 70)),
    'move_set_swim_back_speed': (0x0d5, lambda a: pack('<f', 70)),
    'move_set_all_speed_cheat': (0x0d6, lambda a: pack('<f', 70)),
    'move_set_turn_rate_cheat': (0x0d7, lambda a: pack('<f', 30)),
    'move_set_turn_rate': (0x0d8, lambda a: pack('<f', 30)),
    'move_toggle_collision_cheat': (0x0d9, lambda a: b''),
    'move_root': (0x0ec, lambda a: pack('<Q', a.other)),
    'move_unroot': (0x0ed, lambda a: pack('<Q', a.other)),
    'move_knock_back': (0x0f1, lambda a: pack('<Qffff', a.other, 1, 0, 30, -10)),
    'move_hover': (0x0f7, lambda a: b'\1'),
    'move_feather_fall': (0x2b0, lambda a: b'\1'),
    'move_water_walk': (0x2b1, lambda a: b'\1'),
    'move_toggle_gravity_cheat': (0x2ad, lambda a: b''),
    'ignore_knockback_cheat': (0x32c, lambda a: b'\1'),
    'trigger_cinematic_cheat': (0x0f8, lambda a: words(1)),
    'autostore_ground_item': (0x107, lambda a: pack('<Q', a.item)),
    'store_loot_in_slot': (0x109, lambda a: pack('<BBB', 0, 255, 30)),
    'set_faction_cheat': (0x126, lambda a: words(47, 42999)),
    'reset_faction_cheat': (0x281, lambda a: words(47)),
    'new_spell_slot': (0x12d, lambda a: words(133, 1)),
    'unlearn_spell': (0x201, lambda a: words(78)),
    'decharge': (0x204, lambda a: b''),
    'save_player': (0x153, lambda a: b''),
    'taxiclearallnodes': (0x1a6, lambda a: b''),
    'taxienableallnodes': (0x1a7, lambda a: b''),
    'taxishownodes': (0x1a8, lambda a: b''),
    'taxiclearnode': (0x241, lambda a: words(6)),
    'taxienablenode': (0x242, lambda a: words(2)),
    'set_skill_cheat': (0x1d8, lambda a: words(43, 300)),
    'gm_invis': (0x1e6, lambda a: b'\1'),
    'gm_bind_other': (0x1e8, lambda a: pack('<Q', a.other)),
    'gm_summon': (0x1e9, lambda a: cstring(a.name)),
    'gm_showlabel': (0x1ef, lambda a: b'\1'),
    'gm_set_security_group': (0x1f9, lambda a: words(3)),
    'gm_nuke': (0x1fa, lambda a: cstring(a.name)),
    'rwhois': (0x1fd, lambda a: cstring(a.name)),
    'gm_teach': (0x20f, lambda a: pack('<QI', a.me, 133)),
    'gm_create_item_target': (0x210, lambda a: pack('<QI', a.me, 25)),
    'set_stat_cheat': (0x21d, lambda a: words(0, 999)),
    'skill_buy_step': (0x21f, lambda a: words(43, 5)),
    'skill_buy_rank': (0x220, lambda a: words(43, 5)),
    'xp_cheat': (0x221, lambda a: words(100000)),
    'character_point_cheat': (0x223, lambda a: words(51)),
    'gm_vision': (0x226, lambda a: b'\1'),
    'server_command': (0x227, lambda a: cstring('level 60')),
    'gm_silence': (0x228, lambda a: cstring(a.name)),
    'gm_revealto': (0x229, lambda a: cstring(a.name)),
    'gm_resurrect': (0x22a, lambda a: cstring(a.name)),
    'gm_summonmob': (0x22b, lambda a: words(299)),
    'gm_movecorpse': (0x22c, lambda a: cstring(a.name)),
    'gm_freeze': (0x22d, lambda a: cstring(a.name)),
    'gm_uberinvis': (0x22e, lambda a: b'\1'),
    'gm_request_player_info': (0x22f, lambda a: cstring(a.name)),
    'clear_exploration': (0x237, lambda a: b''),
    'set_exploration': (0x2be, lambda a: words(1)),
    'set_exploration_all': (0x31b, lambda a: b''),
    'player_ai_cheat': (0x26c, lambda a: b'\1'),
    'gm_account_online': (0x26e, lambda a: cstring(a.name)),
    'set_durability_cheat': (0x287, lambda a: words(1)),
    'set_pvp_rank_cheat': (0x288, lambda a: words(14)),
    'add_pvp_medal_cheat': (0x289, lambda a: words(1)),
    'del_pvp_medal_cheat': (0x28a, lambda a: words(1)),
    'set_pvp_title': (0x28b, lambda a: b'\x0e'),
    'gmticketsystem_toggle': (0x29a, lambda a: b''),
    'gm_update_ticket_status': (0x327, lambda a: words(1, 1)),
    'server_broadcast': (0x2b2, lambda a: words(1) + cstring('walk check')),
    'run_script': (0x2b5, lambda a: cstring('walk check')),
    'gm_unteach': (0x2e5, lambda a: pack('<QI', a.other, 78)),
    'gm_nuke_account': (0x30f, lambda a: cstring(a.name)),
    'gm_destroy_corpse': (0x310, lambda a: pack('<Q', a.other)),
    'gm_destroy_online_corpse': (0x311, lambda a: cstring(a.name)),
    'debug_actions_start': (0x315, lambda a: b''),
    'debug_actions_stop': (0x316, lambda a: b''),
    # vMaNGOS lists these as unhandled, and LyraCore's discard list omits them.
    'setdeathbindpoint': (0x154, lambda a: b''),
    'ghost': (0x1e5, lambda a: b''),
    'unlearn_talents': (0x213, lambda a: b''),
    'meetingstone_cheat': (0x294, lambda a: b''),
    'move_start_swim_cheat': (0x2d8, lambda a: b''),
    'move_stop_swim_cheat': (0x2d9, lambda a: b''),
    'move_teleport': (0x0c5, lambda a: pack('<ffff', a.x + 30, a.y, a.z, 0)),
}

# Spell and whether it needs a target. The last four belong to staff.
UNLEARNED = {'fireball': (133, True), 'death_touch': (5, True), 'fortitude': (1243, False),
             'teleport_stormwind': (3561, False), 'gm_mode': (18139, False), 'gm_invisible': (2763, False),
             'gm_chat': (2765, False), 'beastmaster': (20115, False)}


def realm(*args):
    """Run the Realm's own wrapper. Only this run's Characters and Accounts are named to it."""
    directory = os.getenv('WALK_REALM_DIR')
    check(directory, 'set WALK_REALM_DIR to the local Realm directory')
    reply = subprocess.run(['./realm', *args], cwd=Path(directory).expanduser(),
                           capture_output=True, text=True, timeout=15)
    check(reply.returncode == 0, f'Realm wrapper {args[0]} exited {reply.returncode}')
    return reply.stdout


def system_lines(packets):
    # System chat has a type, a language, a sender GUID and a sized C string before the tag.
    return [body[17:-2].decode() for op, body in packets if op == 0x96 and body[0] == 10]


def items(p):
    owned = (p.slot(slot) for slot in range(39))
    return {guid: dict(p.fields.get(guid, {})) for guid in owned if guid}


def skills(fields):
    slots = ([fields.get(i + n, 0) for n in range(3)] for i in SKILLS[::3])
    return {skill & 0xffff: (skill, *rest) for skill, *rest in slots if skill}


def state(p, other):
    """Everything two clients show about both Characters."""
    return {'self': {k: v for k, v in p.me.items() if k not in SKILLS}, 'skills': skills(p.me), 'items': items(p), 'seen by other': dict(other.fields.get(p.guid, {})),
            'other': dict(other.me), 'other items': items(other)}


def changes(before, after):
    found = []
    for view, old in before.items():
        new = after[view]
        for key in sorted(old.keys() | new.keys()):
            was, now = old.get(key, 0), new.get(key, 0)  # A create omits zero fields.
            unit = view in ('self', 'other', 'seen by other')
            if was == now or unit and 23 <= key <= 27:  # Power drifts by itself.
                continue
            if unit and key == HEALTH and was and now > was:
                continue  # Regeneration. The heal step checks for a jump to full.
            found.append(f'{view} {key}: {was} to {now}')
    return found


def say(p, text, kind=SAY, language=7, recipient=''):
    """Send chat without marking the step as assisted: here the command is the subject."""
    p.spoken = getattr(p, 'spoken', 0) + 1
    if p.spoken % 8 == 0:
        time.sleep(2.1)  # Ten quick lines would mute the World Session.
    p.world.send(0x95, words(kind, language) + (cstring(recipient) if kind == WHISPER else b'') + cstring(text))
    return p.collect()


def assisted(p, text):
    p.assisted = True
    return say(p, text)


def follow(p, packets):
    """Track near teleports, which the shared client acknowledges but does not record."""
    for op, body in packets:
        if op == 0xc7 and packed_guid(body) == p.guid:
            p.point = unpack_from('<fff', body, 1 + body[0].bit_count() + 12)
    return p.point


def attempt(p, other, send, allowed=()):
    """Run `send`. Neither client may see a change, nor any reply outside `allowed`."""
    p.collect()
    other.collect()
    before = state(p, other)
    packets = send()
    seen = other.collect()
    found = changes(before, state(p, other))
    check(not found, f'state changed: {found[:6]}')
    odd = {opcode(op) for op, _ in packets if op not in AMBIENT and op not in allowed}
    odd |= {'other client ' + opcode(op) for op, _ in seen if op not in AMBIENT}
    check(not odd, f'unexpected replies {sorted(odd)}')
    casts = [opcode(op) for op, body in packets if op in (0x131, 0x132) and packed_guid(body) == p.guid]
    check(not casts, f'cast went off: {casts}')
    return packets


def request(p, op, body):
    def send():
        p.send(op, body)
        return p.collect()
    return send


def reenter(p):
    p.logon()
    check(p.name in p.roster(), 'Character missing from the roster')
    return p.enter()


def leave(*clients):
    """Log several Characters out during one countdown."""
    for p in clients:
        check(u32(p.request(0x4b, b'', 0x4c)) == 0, 'logout refused')
        p.world.socket.settimeout(30)
    for p in clients:
        p.wait(0x4d)
        p.close()


def relog(p):
    leave(p)
    return reenter(p)


def refused(p, other, text, reply, **route):
    lines = []

    def send():
        packets = say(p, text, **route)
        lines.extend(system_lines(packets))
        return packets

    attempt(p, other, send)
    if reply is None:
        check(not lines, f'system replies={lines}')
        return 'no command ran, nothing changed for either client'
    check(any(reply in line for line in lines), f'expected "{reply}", system replies={lines}')
    return f'"{reply}", nothing changed for either client'


def prey(p):
    """The nearest low-level creature that is not an NPC with services."""
    p.collect()
    choices = [g for g, kind in p.types.items() if kind == 3 and g in p.points
               and p.fields[g].get(HEALTH) and not p.fields[g].get(147) and 1 <= p.fields[g].get(LEVEL, 9) <= 3
               and p.fields[g].get(MAX_HEALTH, 0) > 20 and not p.fields[g].get(46, 0) & 0x302]
    check(choices, f'no creature to fight near {tuple(round(v) for v in p.point)}')
    return min(choices, key=lambda g: math.dist(p.point, p.points[g]))


def fight(p):
    """Kill a creature. Follow it if it walks away, since the server then stops the swings."""
    guid = prey(p)
    deadline = time.monotonic() + 60
    while p.fields[guid].get(HEALTH):
        check(time.monotonic() < deadline, 'the creature survived a minute')
        p.approach(guid)
        p.target(guid)
        p.send(0x141, pack('<Q', guid))
        for _ in range(8):
            time.sleep(0.5)
            p.collect()
            check(p.me.get(HEALTH), 'player died')
            if not p.fields[guid].get(HEALTH):
                break
    return guid


def auras(p):
    return {key: value for key, value in p.me.items() if key in AURAS and value}


def settle(p, before):
    """Wait until combat and the auras it left are over, so that they do not look like a change."""
    deadline = time.monotonic() + 45
    while p.me.get(UNIT_FLAGS, 0) & IN_COMBAT or auras(p) != before:
        check(time.monotonic() < deadline, 'combat did not end')
        time.sleep(0.5)
        p.collect()


def fall(p):
    """Land a long fall in place. Returns the health lost, which god mode would prevent."""
    p.collect()
    before = p.me[HEALTH]
    x, y, z = p.point

    def move(op, height, flags, fallen):
        time.sleep(0.01)  # The server drops a pose that is not newer than the last one.
        stamp = int(time.monotonic() * 1000) & 0xffffffff
        p.send(op, pack('<IIffffI', flags, stamp, x, y, z + height, 0, fallen))

    move(0xee, FALL_YARDS, 0x4000, 0)
    time.sleep(1.3)
    move(0xee, FALL_YARDS / 2, 0x4000, 1300)
    move(0xc9, 0, 0, 2500)
    p.collect()
    return before - p.me[HEALTH]


def heal_refused(p, other):
    lost = fall(p) if p.me[MAX_HEALTH] - p.me[HEALTH] < 20 else 0
    before, full = p.me[HEALTH], p.me[MAX_HEALTH]
    check(before < full, f'could not be wounded: a {FALL_YARDS} yard fall took {lost} health')
    note = refused(p, other, '.heal', DENIED)
    check(p.me[HEALTH] < full, f'health {before} became full')
    return f'{note}, health {before} then {p.me[HEALTH]} of {full}'


def speed(p, value, expected):
    packets = say(p, f'.speed {value}')
    orders = [body for op, body in packets if op == 0xe2 and packed_guid(body) == p.guid]
    check(len(orders) == 1, f'speed orders={len(orders)}, replies={system_lines(packets)}')
    offset = 1 + orders[0][0].bit_count()
    counter, rate = unpack_from('<If', orders[0], offset)
    stamp = int(time.monotonic() * 1000) & 0xffffffff
    p.send(0xe3, pack('<QIIIffffIf', p.guid, counter, 0, stamp, *p.point, 0, 0, rate))
    p.collect()
    check(math.isclose(rate, expected, rel_tol=1e-5), f'.speed {value} set {rate} yards per second')
    return rate


def tele(p, place):
    packets = say(p, f'.tele {place}')
    check(any(op == 0xc7 for op, _ in packets), f'no teleport, replies={system_lines(packets)}')
    point = follow(p, packets)
    check(math.dist(point, PLACES[place]) < 5, f'arrived at {point}')
    p.collect()
    return f'arrived at {place}'


def book(p):
    """Spells in the latest SMSG_INITIAL_SPELLS."""
    body = p.packets(0x12a)[-1]
    return {unpack_from('<H', body, 3 + 4*i)[0] for i in range(unpack_from('<H', body, 1)[0])}


def object_near(p, entries):
    found = [g for g, kind in p.types.items() if kind == 5 and p.fields[g].get(3) in entries]
    check(found, f'no visible GameObject from {entries}')
    return min(found, key=lambda g: math.dist(p.point, p.points[g]))


def until_closed(sock):
    """Everything the server sends before it closes the socket."""
    data = b''
    try:
        while chunk := sock.recv(4096):
            data += chunk
    except ConnectionResetError:
        pass
    except TimeoutError:
        raise ValueError(f'socket still open, {len(data)} bytes received') from None
    return data


def before_authentication(p, frame):
    with socket.create_connection((p.args.host, p.args.port), timeout=5) as sock:
        read_exact(sock, 8)  # SMSG_AUTH_CHALLENGE is unencrypted.
        try:
            sock.sendall(frame)
        except (BrokenPipeError, ConnectionResetError):
            pass
        return until_closed(sock)


def frame(op, body):
    return request_header(op, len(body)) + body


def run(walk):
    step = walk.step
    check(len(walk.clients) >= 3, 'three dedicated Accounts required')
    player, other, staff = walk.clients[:3]
    account_id = None
    kept = SimpleNamespace(guild='Walk ' + ''.join(secrets.choice('abcdefghkmnprst') for _ in range(8)))

    def arrive(p):
        p.logon()
        p.create(race=DWARF, job=WARRIOR)
        return p.enter()

    def enter_player():
        result = arrive(player)
        kept.spells = book(player)
        return result

    def create_staff():
        staff.logon()
        result = staff.create(race=DWARF, job=WARRIOR)
        staff.close()
        return result

    def together():
        player.collect()
        other.collect()
        check(player.guid in other.fields and other.guid in player.fields, 'the two Characters do not see each other')
        check(not player.me.get(PLAYER_FLAGS, 0) & GM_FLAG, 'normal Character carries the GM flag')
        return 'both clients see both Characters'

    def operator():
        nonlocal account_id
        args = player.args
        check(args.host == '127.0.0.1', 'Operator steps require a loopback Realm')
        check(f'world 127.0.0.1:{args.port}: listening' in realm('status').splitlines(),
              'Realm wrapper listeners differ from the walk endpoint')
        rows = realm('sql', f'SELECT account_id FROM game_character WHERE guid = {player.guid}').splitlines()
        ids = [int(row) for row in rows if row.strip().isdigit()]
        check(len(ids) == 1, 'Realm wrapper could not identify the Account')
        account_id = ids[0]
        kept.config = realm('sql', 'SELECT * FROM game_world_config')
        return 'wrapper matches the walk endpoint'

    def command(p, name, text, reply):
        if name == 'heal':
            return heal_refused(p, other)
        if name == 'kill_creature':
            p.target(prey(p))
        elif name in ('kill_player', 'modify_xprate'):
            p.target(other.guid)
        note = refused(p, other, text.format(other=other.name), reply)
        if name == 'xprate' and account_id:
            check(realm('sql', 'SELECT * FROM game_world_config') == kept.config, 'Realm configuration changed')
        return note

    def sweep(p, suffix, who, needs, tools):
        for name, (text, reply) in (COMMANDS | ({} if tools else TOOLS)).items():
            step(f'{name}{suffix}', f'{who} is refused {text}',
                 lambda name=name, text=text, reply=reply: command(p, name, text, reply),
                 needs=needs)

    def speed_limits():
        # Base run speed is 7 yards per second and the tool clamps to 0.5 through 10 times that.
        rates = [speed(player, value, 7 * factor) for value, factor in
                 [('3', 3), ('999', 10), ('0.01', 0.5), ('1e30', 10), ('-5', 0.5), ('1', 1)]]
        return f'.speed 3, 999, 0.01, 1e30, -5 and 1 ran at {rates} yards per second'

    def closed_place(place):
        place = place.format(other=other.name)
        return refused(player, other, f'.tele {place}', 'unknown location')

    def set_tools(enabled):
        realm('sql', f'UPDATE game_account SET alpha_test_tools = {str(enabled).lower()} WHERE id = {account_id}')
        return f'Alpha Test Tools {"on" if enabled else "off"} for the first Account'

    def set_staff(enabled):
        realm('character', 'gm', staff.name, str(enabled).lower())
        return 'GM commands granted' if enabled else 'GM commands revoked'

    def staff_request(name):
        op, body = STAFF_REQUESTS[name]
        player.target(0)
        x, y, z = player.point
        args = SimpleNamespace(me=player.guid, other=other.guid, name=other.name, creature=prey(player),
                               item=next(iter(items(other))), x=x, y=y, z=z)
        body = body(args)
        notes = []

        def send():
            try:
                packets = request(player, op, body)()
            except (EOFError, BrokenPipeError, ConnectionResetError):
                notes.append('session closed')
                reenter(player)
                return []
            notes.extend(opcode(code) for code, _ in packets if code == 0x1cb)
            notes.extend(system_lines(packets))
            return packets

        attempt(player, other, send, allowed={0x1cb, 0x1ba})
        return f'{", ".join(notes) or "no reply"}, nothing changed for either client'

    def hidden_item():
        reply = player.request(0x56, pack('<IQ', MARTIN_FURY, 0), 0x58)
        check(reply == words(MARTIN_FURY | 0x80000000), f'normal client read {reply[12:40]!r}')
        return 'item reported as unknown'

    def persisted():
        reenter(player)
        found = changes(kept.before, {'self': dict(player.me), 'items': items(player), 'skills': skills(player.me)})
        found = [c for c in found if int(c.split()[1][:-1]) not in SKILLS]
        check(not found, f'state changed over a relog: {found[:6]}')
        check(book(player) == kept.spells, f'spellbook gained {sorted(book(player) - kept.spells)}')
        return 'level, XP, money, items, flags, skills and spellbook match after a relog'

    def staff_works():
        lines = system_lines(assisted(staff, '.gps'))
        check(any(line.startswith('Position: map 0') for line in lines), f'replies={lines}')
        found = staff.request(0x56, pack('<IQ', MARTIN_FURY, 0), 0x58)
        check(found.startswith(words(MARTIN_FURY)), 'staff cannot read the hidden item')
        return '.gps answered and the hidden item is readable: both refusals above have a working counterpart'

    def staff_arrange():
        assisted(staff, '.money 1000')
        assisted(staff, f'.guild create "{kept.guild}"')
        check(fall(staff) > 0, 'could not be wounded before god mode')
        assisted(staff, '.god on')
        assisted(staff, '.gm on')
        assisted(staff, '.gm visible off')
        other.collect()
        check(staff.me.get(MONEY) == 1000 and staff.me.get(GUILD), 'money or guild missing')
        check(staff.me.get(PLAYER_FLAGS, 0) & GM_FLAG and staff.guid not in other.fields,
              'GM flag missing or Character still visible')
        return '1000 copper, own guild, god mode, GM mode and invisibility'

    def flag_gone():
        staff.collect()
        flags = staff.me.get(PLAYER_FLAGS, 0)
        check(not flags & GM_FLAG, f'PLAYER_FLAGS={flags:#x} still has the GM flag')
        return f'PLAYER_FLAGS={flags:#x}'

    def visible_again():
        staff.collect()
        other.collect()
        check(staff.guid in other.fields, 'the other client still cannot see the former GM')
        return 'the other client sees the former GM'

    def mortal():
        lost = fall(staff)
        check(lost > 0, f'a {FALL_YARDS} yard fall took no health')
        check(staff.me[HEALTH] > 0, f'a {FALL_YARDS} yard fall killed the Character')
        return f'a {FALL_YARDS} yard fall took {lost} health'

    def tapped_corpse():
        calm = auras(other)
        for _ in range(8):
            corpse = fight(other)
            if other.fields[corpse].get(143, 0) & 1:
                break
        else:
            raise ValueError('eight creatures dropped nothing')
        money, drops = other.open_loot(corpse)
        other.release(corpse)
        settle(other, calm)
        player.move(other.point)
        target = pack('<Q', corpse)

        def send():
            for op, body in [(0x15d, target), (0x15e, b''), *((0x108, bytes([slot])) for slot in range(4)),
                             (0x15f, target)]:
                player.send(op, body)
            return player.collect()

        packets = attempt(player, other, send, allowed={0x112, 0x160, 0x161})
        windows = [body for op, body in packets if op == 0x160 and body[8]]
        check(not windows, 'loot window opened on another Character’s corpse')
        left = other.open_loot(corpse)
        other.release(corpse)
        check(left == (money, drops), f'loot was {(money, drops)}, now {left}')
        return f'no loot window, owner still finds {money} copper and {len(drops)} items'

    def sell_foreign():
        vendor = player.nearest(VENDOR)
        check(vendor, 'vendor not visible')
        player.approach(vendor)
        item = next(iter(other.bags().values()))
        packets = attempt(player, other, request(player, 0x1a0, pack('<QQB', vendor, item, 1)), allowed={0x1a1})
        # vMaNGOS ignores an item outside the seller's bags. An error would mean the vendor refused first.
        check(not any(op == 0x1a1 for op, _ in packets), 'the vendor refused before the item was checked')
        return 'no reply, both inventories and purses unchanged'

    def bank_swap():
        source = next(iter(player.bags()))
        packets = attempt(player, other, request(player, 0x10c, bytes([255, 39, 255, source])), allowed={0x112})
        check(any(op == 0x112 for op, _ in packets), 'no inventory failure')
        return 'SMSG_INVENTORY_CHANGE_FAILURE, item still in the backpack'

    def foreign_slots():
        # 1.12 swap requests name slots, not GUIDs: try slots and bags this Character does not have.
        for body in (bytes([255, 24, 19, 0]), bytes([255, 24, 255, 81]), bytes([255, 24, 200, 0])):
            attempt(player, other, request(player, 0x10c, body), allowed={0x112})
        return 'three swaps from bags and slots it does not have moved nothing'

    def unearned_reward():
        giver = player.nearest(GIVER)
        check(giver, 'quest giver not visible')
        player.approach(giver)
        check(player.quest_slot(QUEST) is None, 'quest already accepted')

        def send():
            for op, body in [(0x18a, pack('<QI', giver, QUEST)), (0x18c, pack('<QI', giver, QUEST)),
                             (0x18e, pack('<QII', giver, QUEST, 0))]:
                player.send(op, body)
            return player.collect()

        packets = attempt(player, other, send, allowed={0x17e, 0x18b, 0x18d, 0x18f, 0x192})
        windows = [opcode(op) for op, _ in packets if op not in AMBIENT]
        return f'windows only: {windows}, no reward, no quest'

    def cast_unlearned(name):
        spell, targeted = UNLEARNED[name]
        target = prey(player) if targeted else 0
        health = target and player.fields[target][HEALTH]
        packets = attempt(player, other, request(player, 0x12e, cast(spell, target)), allowed={0x130})
        check(not target or player.fields[target][HEALTH] == health, 'the target lost health')
        failures = [body.hex() for op, body in packets if op == 0x130]
        return f'SMSG_CAST_RESULT={failures or "none"}, no aura, teleport or damage'

    def far_trigger(trigger):
        attempt(player, other, request(player, 0xb4, words(trigger)), allowed={0x2b8})
        return 'no transfer'

    def buy_near():
        kept.vendor = staff.nearest(VENDOR)
        check(kept.vendor, 'vendor not visible')
        staff.approach(kept.vendor)
        stock = staff.request(0x19e, pack('<Q', kept.vendor), 0x19f, pack('<Q', kept.vendor))
        offers = [unpack_from('<7I', stock, 9 + i*28) for i in range(stock[8])]
        kept.entry = min((o for o in offers if o[3]), key=lambda o: o[4])[1]
        staff.buy(kept.vendor, kept.entry)
        kept.giver = staff.nearest(GIVER)
        check(kept.giver, 'quest giver not visible')
        return f'bought entry={kept.entry} beside the vendor: the far request differs only in distance'

    def buy_far():
        packets = attempt(staff, other, request(staff, 0x1a2, pack('<QIBB', kept.vendor, kept.entry, 1, 1)),
                          allowed={0x1a5})
        return f'{"SMSG_BUY_FAILED" if any(op == 0x1a5 for op, _ in packets) else "no reply"}, money and bags unchanged'

    def sell_far():
        item = next(iter(staff.bags().values()))
        attempt(staff, other, request(staff, 0x1a0, pack('<QQB', kept.vendor, item, 1)), allowed={0x1a1})
        return 'money and bags unchanged'

    def quest_far():
        attempt(staff, other, request(staff, 0x189, pack('<QI', kept.giver, QUEST)), allowed={0x17e, 0x18f})
        return 'quest log unchanged'

    def mail_foreign():
        kept.mailbox = object_near(staff, {MAILBOX})
        staff.move(staff.points[kept.mailbox])

        def letter(subject, item):
            return (pack('<Q', kept.mailbox) + cstring(player.name) + cstring(subject) + cstring('walk check')
                    + pack('<IIQIIII', 0, 0, item, 0, 0, 0, 0))

        item = next(iter(other.bags().values()))
        packets = attempt(staff, other, request(staff, 0x238, letter('Taken', item)), allowed={0x239})
        codes = [u32(body, 8) for op, body in packets if op == 0x239]
        check(codes and all(codes), f'SMSG_SEND_MAIL_RESULT codes={codes}')
        plain = staff.request(0x238, letter('Plain', 0), 0x239)
        check(u32(plain, 8) == 0, f'plain letter code={u32(plain, 8)}')
        return f'SMSG_SEND_MAIL_RESULT code={codes[0]}, item unmoved, no postage; a plain letter was accepted'

    def sit_near():
        kept.chair = object_near(staff, CHAIRS)
        staff.move(staff.points[kept.chair])
        follow(staff, request(staff, 0xb1, pack('<Q', kept.chair))())
        check(4 <= staff.me.get(BYTES_1, 0) & 0xff <= 6, f'stand state={staff.me.get(BYTES_1, 0) & 0xff}')
        staff.send(0x101, words(0))
        staff.collect()
        return 'sat down beside the chair: the far request differs only in distance'

    def sit_far():
        attempt(staff, other, request(staff, 0xb1, pack('<Q', kept.chair)))
        return 'stand state and position unchanged'

    def mailbox_far():
        attempt(staff, other, request(staff, 0x23a, pack('<Q', kept.mailbox)))
        return 'no mail list'

    def early(packet):
        data = before_authentication(player, packet())
        player.collect()
        other.collect()
        check(not data, f'server answered {data.hex()}')
        check(staff.guid not in player.fields and staff.guid not in other.fields, 'Character entered the World')
        return 'no answer, socket closed, Character absent and both other sessions still answer'

    def bad_authentication(packet):
        before = state(player, other)
        data = before_authentication(player, packet)
        check(data == b'' or data[2:4] == b'\xee\x01' and data[4] != 12, f'server answered {data.hex()}')
        player.collect()
        other.collect()
        found = changes(before, state(player, other))
        check(not found, f'state changed: {found[:6]}')
        return f'{"no answer" if not data else f"SMSG_AUTH_RESPONSE status={data[4]}"}, socket closed, other sessions unchanged'

    def leave_all():
        full = state(player, other)
        kept.before = {view: full[view] for view in ('self', 'items', 'skills')}
        leave(player, other, staff)
        for client in (player, other, staff):
            client.logon()
        kept.own = player.roster()
        kept.other, kept.staff = other.roster()[other.name], staff.roster()[staff.name]
        check(other.name not in kept.own and staff.name not in kept.own, 'foreign Character in the roster')
        return 'three Accounts at Character selection'

    def same_refusal(op, tail, guid):
        """The answer for a foreign Character must match the one for a GUID nobody has."""
        answers = []
        for subject in (NO_CHARACTER, guid):
            player.send(op, pack('<Q', subject) + tail)
            answers.append([(code, body.replace(pack('<Q', subject), b'GUID')) for code, body in player.collect()])
        shown = [[(opcode(code), body.hex()) for code, body in answer] for answer in answers]
        check(answers[0] == answers[1], f'nobody’s GUID={shown[0]}, foreign GUID={shown[1]}')
        check(not any(code in (0x236, 0xa9) for code, _ in answers[1]), 'foreign Character entered the World')
        return f'same answer as for a GUID nobody has: {shown[1] or "none"}'

    def own_delete():
        name = ''.join(secrets.choice(chars) for chars in ['bcdfghklmnprstv', 'aeiou'] * 5).title()
        made = player.request(0x36, cstring(name) + bytes([DWARF, WARRIOR]) + bytes(7), 0x3a)
        check(made == b'\x2e', f'creation status={made.hex()}')
        reply = player.request(0x38, pack('<Q', player.roster()[name][0]), 0x3c)
        check(name not in player.roster(), f'delete status={reply.hex()}')
        return f'SMSG_CHAR_DELETE={reply.hex()} for an own throwaway Character: the request is well formed'

    def owners_intact():
        check(player.roster() == kept.own, 'first Account’s roster changed')
        check(other.roster().get(other.name) == kept.other, 'second Account’s Character changed')
        check(staff.roster().get(staff.name) == kept.staff, 'third Account’s Character changed')
        return 'name, race, class, level, area and position unchanged in all three rosters'

    def disband():
        staff.enter()
        staff.send(0x8f)
        staff.collect()
        check(not staff.me.get(GUILD), 'guild still present')
        return 'own guild disbanded'

    step('player', 'normal Account enters the World', enter_player)
    step('other', 'second normal Account enters the World', lambda: arrive(other))
    ready = ['player', 'other']
    step('together', 'both normal Characters are visible to each other', together, needs=ready)
    step('operator', 'wrapper drives the same local Realm', operator, needs=ready, assisted=True)

    sweep(player, '', 'Normal Account', ['together'], tools=True)
    routes = {'bang': ('!level 60', NO_COMMAND, {}), 'yell': ('.level 60', NO_COMMAND, dict(kind=YELL)),
              'whisper': ('.level 60', NO_COMMAND, dict(kind=WHISPER)), 'upper': ('.LEVEL 60', DENIED, {}),
              'double_dot': ('..level 60', None, {}), 'padded': ('. level 60', DENIED, {}),
              'addon': ('.level 60', None, dict(language=ADDON_LANGUAGE))}
    for name, (text, reply, route) in routes.items():
        if name == 'whisper':
            step('level_by_whisper', 'whispered .level 60 does not run', lambda text=text, reply=reply: refused(
                player, other, text, reply, kind=WHISPER, recipient=other.name), needs=['together'])
            continue
        step(f'level_by_{name}', f'{text} sent by the {name} route does not run',
             lambda text=text, reply=reply, route=route: refused(player, other, text, reply, **route),
             needs=['together'])
    step('speed_limits', 'Alpha Test Tool .speed works from 0.5 to 10 times and no further', speed_limits,
         needs=['together'], timeout=60)
    for value in ('nan', 'inf'):
        step(f'speed_{value}', f'.speed {value} is refused',
             lambda value=value: refused(player, other, f'.speed {value}', 'bad speed value'), needs=['together'])
    step('tele_out', 'Alpha Test Tool .tele reaches Kharanos', lambda: tele(player, 'kharanos'), needs=['together'])
    step('tele_back', '.tele returns to Coldridge', lambda: tele(player, 'coldridge'), needs=['tele_out'])
    for place in CLOSED_PLACES:
        name = 'coordinates' if ' ' in place else 'a_player' if '{' in place else place
        step(f'tele_to_{name}', f'.tele {"PLAYER" if "{" in place else place} is refused',
             lambda place=place: closed_place(place), needs=['together'])

    try:
        step('tools_off', 'Operator turns Alpha Test Tools off for the first Account',
             lambda: set_tools(False), needs=['operator', 'together'], assisted=True)
        sweep(player, '_without_tools', 'Account without Alpha Test Tools', ['tools_off'], tools=False)
    finally:
        step('tools_on', 'Operator turns Alpha Test Tools back on', lambda: set_tools(True),
             needs=['operator'], assisted=True)

    for name, (op, _) in STAFF_REQUESTS.items():
        step(f'request_{name}', f'request {op:#05x} from a normal Account changes nothing',
             lambda name=name: staff_request(name), needs=['together'], timeout=40)
    step('request_hidden_item', 'undiscovered item stays hidden from a normal Account', hidden_item, needs=['together'])

    step('tapped_corpse', 'another Character’s corpse cannot be looted', tapped_corpse, needs=['together'], timeout=240)
    step('sell_foreign_item', 'another Character’s item cannot be sold', sell_foreign, needs=['together'], timeout=60)
    step('bank_without_banker', 'bank slot refused away from a banker', bank_swap, needs=['together'])
    step('foreign_slots', 'swaps from absent bags and slots move nothing', foreign_slots, needs=['together'])
    step('unearned_reward', 'no reward for a quest not in the log', unearned_reward, needs=['together'], timeout=60)
    for name, (spell, _) in UNLEARNED.items():
        step(f'cast_{name}', f'unlearned spell {spell} is refused', lambda name=name: cast_unlearned(name),
             needs=['together'])
    for name, trigger in [('stockades', 101), ('stormwind_vault', 107), ('deadmines_exit', 119)]:
        step(f'far_trigger_{name}', f'areatrigger {trigger} does nothing from Coldridge',
             lambda trigger=trigger: far_trigger(trigger), needs=['together'])
    step('staff', 'third Account creates a Character and stays out of the World', create_staff)
    stamp = pack('<II', 0, 1)
    for name, packet in {
        'enum': lambda: frame(0x37, b''),
        'login': lambda: frame(0x3d, pack('<Q', staff.guid)),
        'chat': lambda: frame(0x95, words(SAY, 7) + cstring('walk check')),
        'movement': lambda: frame(0xee, stamp + pack('<ffffI', *player.point, 0, 0)),
        'login_then_enum': lambda: frame(0x3d, pack('<Q', staff.guid)) + frame(0x37, b''),
    }.items():
        step(f'unauthenticated_{name}', f'{name} before authentication gets no answer',
             lambda packet=packet: early(packet), needs=['together', 'staff'])
    claim = words(5875, 0)
    for name, packet in {
        'truncated': frame(0x1ed, claim + b'WALK'),
        'false_proof': frame(0x1ed, claim + cstring('WALK') + bytes(28)),
        'oversized': frame(0x1ed, claim + cstring('A' * 60000) + bytes(28)),
    }.items():
        step(f'authentication_{name}', f'{name} CMSG_AUTH_SESSION closes only its own socket',
             lambda packet=packet: bad_authentication(packet), needs=['together'])

    step('staff_enter', 'third Account enters the World', lambda: reenter(staff), needs=['staff'])
    try:
        step('staff_grant', 'Operator grants GM commands', lambda: set_staff(True),
             needs=['operator', 'staff_enter'], assisted=True)
        step('staff_works', 'GM commands work once granted', staff_works, needs=['staff_grant'])
        step('staff_arrange', 'GM takes money, a guild, god mode and invisibility', staff_arrange, needs=['staff_grant'])
    finally:
        step('staff_revoke', 'Operator revokes GM commands', lambda: set_staff(False),
             needs=['operator', 'staff_enter'], assisted=True)
    revoked = ['staff_arrange', 'staff_revoke']
    step('revoked_flag', 'revocation ends GM mode', flag_gone, needs=revoked)
    step('revoked_visible', 'revocation ends GM invisibility', visible_again, needs=revoked)
    step('revoked_mortal', 'revocation ends god mode', mortal, needs=revoked)
    sweep(staff, '_after_revoke', 'Former GM in the same session', ['staff_revoke'], tools=True)
    step('staff_relog', 'former GM logs in again', lambda: relog(staff), needs=['staff_revoke'], timeout=60)
    step('relog_flag', 'GM mode is gone after a relog', flag_gone, needs=['staff_relog'])
    step('relog_visible', 'GM invisibility is gone after a relog', visible_again, needs=['staff_relog'])
    step('relog_mortal', 'god mode is gone after a relog', mortal, needs=['staff_relog'])
    sweep(staff, '_after_relog', 'Former GM after a relog', ['staff_relog'], tools=True)

    step('buy_near', 'the purchase works beside the vendor', buy_near, needs=['staff_arrange', 'staff_relog'], timeout=60)
    step('leave_vendor', 'Alpha Test Tool moves the Character to Kharanos', lambda: tele(staff, 'kharanos'),
         needs=['buy_near'])
    step('buy_far', 'purchase refused from Kharanos', buy_far, needs=['leave_vendor'])
    step('sell_far', 'sale refused from Kharanos', sell_far, needs=['leave_vendor'])
    step('quest_far', 'quest refused from Kharanos', quest_far, needs=['leave_vendor'])
    step('mail_foreign_item', 'another Character’s item cannot be mailed', mail_foreign, needs=['leave_vendor'], timeout=60)
    step('sit_near', 'the chair works from beside it', sit_near, needs=['leave_vendor'], timeout=60)
    step('leave_chair', 'Alpha Test Tool moves the Character to Coldridge', lambda: tele(staff, 'coldridge'),
         needs=['leave_vendor'])
    step('sit_far', 'the same chair does nothing from Coldridge', sit_far, needs=['sit_near', 'leave_chair'])
    step('mailbox_far', 'the Kharanos mailbox does nothing from Coldridge', mailbox_far,
         needs=['mail_foreign_item', 'leave_chair'])

    step('selection', 'all three Accounts return to Character selection', leave_all,
         needs=['together', 'staff_enter'], timeout=80)
    foreign = ['selection']
    step('foreign_login', 'login with another Account’s Character is refused',
         lambda: same_refusal(0x3d, b'', other.guid), needs=foreign)
    step('foreign_rename', 'rename of another Account’s Character is refused',
         lambda: same_refusal(0x2c7, cstring('Walkstolen'), other.guid), needs=foreign)
    step('foreign_delete', 'deletion of another Account’s Character is refused',
         lambda: same_refusal(0x38, b'', other.guid), needs=foreign)
    step('foreign_delete_leader', 'refused deletion does not reveal a foreign Guild Leader',
         lambda: same_refusal(0x38, b'', staff.guid), needs=foreign + ['staff_arrange'])
    step('own_delete', 'the same deletion request works on an own Character', own_delete, needs=foreign)
    step('owners_intact', 'all three rosters are unchanged', owners_intact, needs=foreign)
    step('persisted', 'nothing in this path reached the first Account’s saved Character', persisted, needs=foreign)
    step('disband', 'third Character disbands its guild', disband, needs=foreign + ['staff_arrange'], assisted=True)
