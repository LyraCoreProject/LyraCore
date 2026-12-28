"""One Headless Client and its visible world."""

from collections import Counter
from contextlib import closing
import math
import os
from pathlib import Path
import secrets
from struct import pack, unpack_from
import subprocess
import time

from headless import Logon, World, packed_guid
from walk_wire import characters, listed_realms, opcode, u32, updates


def check(condition, message):
    if not condition:
        raise ValueError(message)


def operator_command(variable, *args):
    """Run the Realm's operator command in the Realm folder that `variable` names.

    A Source Checkout Realm has a ./realm wrapper. A Release folder is driven by lyracore.
    """
    directory = os.getenv(variable)
    check(directory, f'set {variable} to the local Realm directory')
    directory = Path(directory).expanduser()
    command = './realm' if (directory / 'realm').is_file() else 'lyracore'
    reply = subprocess.run([command, *args], cwd=directory, capture_output=True, text=True,
                           timeout=15)
    check(reply.returncode == 0, f'{command} {args[0]} exited {reply.returncode}')
    return reply.stdout


class Client:
    def __init__(self, args, name, password):
        self.args = args
        self.account = name
        self.password = password
        self.world = None
        self.guid = None
        self.fields, self.points, self.types, self.standing = {}, {}, {}, {}
        self.reset_trace()

    def reset_trace(self):
        self.events = []
        self.pending = None
        self.assisted = False

    def trace(self):
        counts = Counter(op for op, _ in self.events)
        names = [opcode(op) + (f' x{n}' if n > 1 else '') for op, n in counts.items()]
        details = []
        for op, body in self.events:
            if op in (0x3a, 0x41, 0x4c, 0x112, 0x18f, 0x192, 0x1ee):
                details.append(f'{opcode(op)}={body.hex()}')
            if op in (0x199, 0x191) and len(body) >= 16:
                details.append(f'{opcode(op)}={unpack_from("<IIII", body)}')
            if op == 0x1fc and len(body) >= 13:
                details.append(f'environment kind={body[8]} damage={u32(body, 9)}')
            if op == 0x96 and b'permission denied' in body:
                details.append('permission denied')
        if self.pending:
            details.append(f'waiting for {self.pending}')
        return ', '.join(names[-12:] + details[-3:])

    def packets(self, op):
        return [body for code, body in self.events if op == code]

    def close(self):
        if self.world:
            self.world.close()
            self.world = None

    def logon(self):
        self.close()
        with closing(Logon(self.args.logon_port, host=self.args.host)) as login:
            status = login.challenge(self.account)
            check(status == 0, f'CMD_AUTH_LOGON_CHALLENGE status={status}')
            status, key = login.prove(self.password)
            check(status == 0, f'CMD_AUTH_LOGON_PROOF status={status}')
            realms = list(listed_realms(login.realms()))
            flags = [flags for address, flags in realms if address.endswith(f':{self.args.port}')]
            check(any(not flag & 3 for flag in flags),
                  f'CMD_REALM_LIST count={len(realms)}, matching Realm flags={flags}')
        self.world = World(self.args.port, self.account, key=key, host=self.args.host)
        op, body = self.receive()
        check(op == 0x1ee and body[0] == 12, f'{opcode(op)} status={body[0]}')
        self.world.keep_alive()
        return f'CMD_REALM_LIST count={len(realms)}, SMSG_AUTH_RESPONSE OK'

    def send(self, op, body=b''):
        if op == 0x95 and body[8:].startswith((b'.', b'!')):
            self.assisted = True
        self.world.send(op, body)

    def receive(self):
        packet = self.world.read()
        self.observe(*packet)
        return packet

    def wait(self, op, prefix=b''):
        self.pending = opcode(op)
        while True:
            code, body = self.receive()
            if code == op and body.startswith(prefix):
                self.pending = None
                return body

    def collect(self, auto_ack=True):
        packets = self.world.collect(auto_ack)
        for packet in packets:
            self.observe(*packet)
        return packets

    def request(self, op, body, reply, prefix=b''):
        self.send(op, body)
        return self.wait(reply, prefix)

    def observe(self, op, body):
        if op == 0x1dd:
            return
        self.events.append((op, body))
        if op == 0xa9:
            for guid, kind, point, fields in updates(body):
                if fields is None:
                    self.forget(guid)
                    continue
                if kind is not None:
                    self.types[guid] = kind
                    self.fields[guid] = {}
                if point:
                    self.points[guid] = point
                self.fields.setdefault(guid, {}).update(fields)
        elif op == 0xaa:
            self.forget(unpack_from('<Q', body)[0])
        elif op == 0xdd:
            guid = packed_guid(body)
            offset = 1 + body[0].bit_count()
            mode = body[offset + 16]
            if guid in self.points:
                dest = offset + 29 + {2: 12, 3: 8, 4: 4}.get(mode, 0)
                self.points[guid] = unpack_from('<fff', body, dest if len(body) >= dest + 12 else offset)
        elif op == 0x122:
            self.standing = {i: unpack_from('<i', body, 5 + 5*i)[0] for i in range(u32(body))}
        elif op == 0x124:
            for i in range(u32(body)):
                index, value = unpack_from('<Ii', body, 4 + 8*i)
                self.standing[index] = value
        elif op == 0x129:
            self.buttons = unpack_from('<120I', body)
        elif op == 0x236:
            self.map, *xyz = unpack_from('<Ifff', body)
            self.point = tuple(xyz)

    def forget(self, guid):
        self.fields.pop(guid, None)
        self.types.pop(guid, None)
        self.points.pop(guid, None)

    def roster(self):
        return dict(characters(self.request(0x37, b'', 0x3b)))

    def create(self, race=1, job=1):
        self.name = ''.join(secrets.choice(chars) for chars in ['bcdfghklmnprstv', 'aeiou'] * 5).title()
        body = self.name.encode() + bytes([0, race, job]) + bytes(7)
        reply = self.request(0x36, body, 0x3a)
        check(reply == b'\x2e', f'creation status={reply.hex()}')
        self.identity = self.roster().get(self.name)
        check(self.identity, 'new character absent from SMSG_CHAR_ENUM')
        self.guid = self.identity[0]
        check(self.identity[1:4] == (race, job, 1), f'race/class/level={self.identity[1:4]}')
        return f'SMSG_CHAR_CREATE OK, SMSG_CHAR_ENUM race={race} class={job} level=1'

    def enter(self):
        self.fields.clear()
        self.points.clear()
        self.types.clear()
        self.standing.clear()
        self.point = self.buttons = None
        self.world.guid = self.guid
        self.send(0x3d, pack('<Q', self.guid))
        self.collect()
        check(self.types.get(self.guid) == 4 and self.point and self.buttons,
              f'own type={self.types.get(self.guid)}, position={self.point}, bars={bool(self.buttons)}')
        self.send(0x26a, pack('<Q', self.guid))
        if self.packets(0xfa):
            self.send(0xfc)
            self.collect()
        return f'SMSG_LOGIN_VERIFY_WORLD map={self.map} xyz={tuple(round(v, 2) for v in self.point)}, self create'

    def logout(self):
        reply = self.request(0x4b, b'', 0x4c)
        check(u32(reply) == 0, f'logout refused {reply.hex()}')
        self.world.socket.settimeout(30)
        self.wait(0x4d)
        self.close()
        return 'SMSG_LOGOUT_COMPLETE'

    @property
    def me(self):
        return self.fields[self.guid]

    def slot(self, index):
        field = 486 + index * 2
        return self.me.get(field, 0) | self.me.get(field + 1, 0) << 32

    def bags(self):
        return {slot: self.slot(slot) for slot in range(23, 39) if self.slot(slot)}

    def count(self, entry):
        return sum(self.fields[item][14] for item in self.bags().values()
                   if self.fields[item][3] == entry)

    def quest_slot(self, quest):
        return next((i for i in range(20) if self.me.get(198 + 3*i) == quest), None)

    def nearest(self, entry=None, npc_flag=0):
        choices = [g for g, kind in self.types.items() if kind == 3 and g in self.points
                   and self.fields[g].get(22) and (entry is None or self.fields[g].get(3) == entry)
                   and (not npc_flag or self.fields[g].get(147, 0) & npc_flag)]
        if not choices:
            return None
        return min(choices, key=lambda g: math.dist(self.point, self.points[g]))

    def move(self, point):
        start = self.point
        distance = math.dist(start, point)
        angle = math.atan2(point[1] - start[1], point[0] - start[0])
        steps = max(1, math.ceil(distance / 2.5))
        for i in range(steps + 1):
            if i:
                time.sleep(distance / steps / 6.5)
            xyz = tuple(a + (b - a) * i / steps for a, b in zip(start, point))
            stamp = int(time.monotonic() * 1000) & 0xffffffff
            self.send(0xb5 if not i else 0xb7 if i == steps else 0xee,
                      pack('<IIffffI', int(i < steps), stamp, *xyz, angle, 0))
            self.point = xyz
        self.collect()

    def approach(self, guid):
        dest = self.points[guid]
        distance = math.dist(self.point, dest)
        fraction = max(0, 1 - 2 / max(distance, 0.01))
        self.move(tuple(a + (b - a) * fraction for a, b in zip(self.point, dest)))
        angle = math.atan2(dest[1] - self.point[1], dest[0] - self.point[0])
        self.send(0xda, pack('<IIffffI', 0, int(time.monotonic()*1000) & 0xffffffff,
                             *self.point, angle, 0))

    def target(self, guid):
        self.send(0x13d, pack('<Q', guid))

    def attack_until_dead(self, guid):
        check(self.fields[guid].get(22), 'target not alive')
        self.target(guid)
        self.send(0x141, pack('<Q', guid))
        while self.fields[guid][22]:
            op, _ = self.receive()
            check(self.me.get(22), 'player died')
            if op in (0x145, 0x146):
                self.approach(guid)
        self.collect()
        check(pack('<QQ', self.guid, guid) in self.packets(0x143), 'missing SMSG_ATTACKSTART')

    def gossip(self, guid):
        self.send(0x17b, pack('<Q', guid))
        while True:
            op, body = self.receive()
            if op in (0x17d, 0x185, 0x188, 0x18b, 0x18d) and body.startswith(pack('<Q', guid)):
                return op, body

    def accept(self, guid, quest):
        pair = pack('<QI', guid, quest)
        self.request(0x186, pair, 0x188, pair)
        self.send(0x189, pair)
        self.collect()
        slot = self.quest_slot(quest)
        check(slot is not None, f'quest {quest} absent from log')
        return f'SMSG_QUESTGIVER_QUEST_DETAILS, quest={quest} slot={slot}'

    def turn_in(self, guid, quest, choice=0):
        pair = pack('<QI', guid, quest)
        self.send(0x18a, pair)
        while True:
            op, body = self.receive()
            if body.startswith(pair) and op in (0x18b, 0x18d):
                if op == 0x18b:
                    self.request(0x18c, pair, 0x18d, pair)
                break
        self.send(0x18e, pair + pack('<I', choice))
        replies = self.collect()
        awards = [b for op, b in replies if op == 0x191 and u32(b) == quest]
        check(len(awards) == 1 and self.quest_slot(quest) is None,
              f'quest={quest} completions={len(awards)} slot={self.quest_slot(quest)}')
        return awards[0]

    def open_loot(self, guid):
        target = pack('<Q', guid)
        body = self.request(0x15d, target, 0x160, target)
        if body[8:] == bytes([0, 4]) and guid in self.points:  # LOOT_ERROR_TOO_FAR
            self.move(self.points[guid])
            body = self.request(0x15d, target, 0x160, target)
        check(body[8] != 0, f'loot error={body[9]}')
        return u32(body, 9), [unpack_from('<BII', body, 14 + i*22) for i in range(body[13])]

    def release(self, guid):
        target = pack('<Q', guid)
        ack = pack('<QB', guid, 1)
        for op, body in reversed(self.events):
            if op == 0x160 and body.startswith(target):
                break
            if op == 0x161 and body.startswith(ack):
                return
        self.request(0x15f, target, 0x161, ack)

    def loot(self, guid, opened=None):
        money, items = self.open_loot(guid) if opened is None else opened
        if money:
            before = self.me.get(1176, 0)
            self.send(0x15e)
            replies = self.collect()
            delta = self.me.get(1176, 0) - before
            check(delta == money and replies.count((0x165, b'')) == 1,
                  f'loot copper={money} change={delta}')
        for slot, entry, count in items:
            before = self.count(entry)
            self.send(0x108, bytes([slot]))
            replies = self.collect()
            delta = self.count(entry) - before
            check(delta == count and replies.count((0x162, bytes([slot]))) == 1,
                  f'loot entry={entry} count={count} change={delta}')
        self.release(guid)
        return money, items

    def buy(self, vendor, entry, count=1):
        before = self.count(entry)
        self.send(0x1a2, pack('<QIBB', vendor, entry, count, 1))
        self.collect()
        check(self.count(entry) > before, f'no increase in item {entry}')

    def sell(self, vendor, item, count=1):
        entry = self.fields[item][3]
        body = self.request(0x56, pack('<IQ', entry, item), 0x58, pack('<I', entry))
        offset = 12
        for _ in range(4):
            offset = body.index(0, offset) + 1
        price = u32(body, offset + 16) * count
        before, copper = self.count(entry), self.me.get(1176, 0)
        self.send(0x1a0, pack('<QQB', vendor, item, count))
        self.collect()
        delta = self.me.get(1176, 0) - copper
        check(price > 0 and delta == price and self.count(entry) == before - count,
              f'item {entry} price={price} copper change={delta} sold={before-self.count(entry)}')
        return f'entry={entry} sold={count} copper +{delta}'

    def equip(self, slot):
        item = self.bags()[slot]
        self.send(0x10a, bytes([255, slot]))
        self.collect()
        equipped = [i for i in range(19) if self.slot(i) == item]
        check(len(equipped) == 1 and item not in self.bags().values(), f'equipment slots={equipped}')
        return f'entry={self.fields[item][3]} equipped slot={equipped[0]}'

    def chat(self, text, language=7):
        self.send(0x95, pack('<II', 0, language) + text.encode() + b'\0')
        return [body for op, body in self.collect() if op == 0x96]
