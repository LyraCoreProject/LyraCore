"""Play a fresh Warrior of each race using the visible world and NPC menus."""

from collections import Counter
import math
from struct import pack, unpack_from
import time

from walk_client import check
from walk_wire import u32

EXCLUSIVE = 'Kills and loots shared starter creatures across all eight starts.'


FRIENDLY = 35  # FactionTemplate.dbc
UNAVAILABLE = 0x0208018a  # Not selectable, in combat, immune, not attackable, player controlled or spawning.

# Race, map, zone, services and hunting ground outside the initial view.
STARTS = {
    'human': (1, 0, 12, None, (-8795, -147, 82)),
    'dwarf': (3, 0, 1, (-6117, 390, 395), (-6285, 335, 380)),
    'gnome': (7, 0, 1, (-6117, 390, 395), (-6285, 335, 380)),
    'night_elf': (4, 1, 141, (10430, 790, 1335), (10275, 815, 1338)),
    'orc': (2, 1, 14, None, (-510, -4270, 42)),
    'troll': (8, 1, 14, None, (-510, -4270, 42)),
    'tauren': (6, 1, 215, None, (-2980, -295, 53)),
    'undead': (5, 0, 85, (1815, 1600, 96), (1925, 1615, 85)),
}


def visible(p):
    units = [g for g, kind in p.types.items()
             if kind == 3 and g in p.points and p.fields[g].get(22)]
    return sorted(units, key=lambda g: math.dist(p.point, p.points[g]))


def scene(p):
    counts = Counter((p.fields[g][3], p.fields[g][34], p.fields[g].get(147, 0))
                     for g in visible(p))
    return f'visible (entry, level, NPC flags)={dict(counts)}'


def after_strings(body, offset, count):
    for _ in range(count):
        offset = body.index(0, offset) + 1
    return offset


def offers(p, giver):
    op, body = p.gossip(giver)
    if op == 0x188:
        return [u32(body, 8)]
    if op == 0x17d:
        offset = 16
        for _ in range(u32(body, 12)):
            offset = after_strings(body, offset + 6, 1)
        count = u32(body, offset)
        offset += 4
    else:
        check(op == 0x185, f'expected quest menu, got {op:#x}')
        offset = after_strings(body, 8, 1) + 8
        count = body[offset]
        offset += 1
    quests = []
    for _ in range(count):
        if u32(body, offset + 4) == 5:
            quests.append(u32(body, offset))
        offset = after_strings(body, offset + 12, 1)
    return quests


def statuses(p):
    givers = [g for g in visible(p) if p.fields[g].get(147, 0) & 2]
    for g in givers:
        p.send(0x182, pack('<Q', g))
    replies = {unpack_from('<Q', b)[0]: u32(b, 8)
               for op, b in p.collect() if op == 0x183}
    return {g: replies.get(g) for g in givers}


class Quest:
    def __init__(self, p, giver, menu, quest):
        self.id = quest
        self.giver = giver
        self.point = p.points[giver]
        self.menu = menu
        p.accept(giver, quest)
        key = pack('<I', quest)
        body = p.request(0x5c, key, 0x5d, key)
        self.next = u32(body, 36)
        self.money = u32(body, 40)
        self.rewards = Counter()
        for offset in range(60, 100, 8):  # Fixed rewards and choice zero.
            entry, count = unpack_from('<II', body, offset)
            if entry:
                self.rewards[entry] += count
        self.text = body[156:].split(b'\0', 4)[1].lower()
        self.kills = {}
        self.items = {}
        self.counts = Counter()
        offset = after_strings(body, 156, 4)
        for i in range(4):
            entry, required, item, count = unpack_from('<4I', body, offset + i*16)
            if entry and required:
                self.kills[entry] = (i, required)
            if item and count:
                self.items[item] = (i, count)

    def verify(self, p):
        slot = p.quest_slot(self.id)
        check(slot is not None, f'quest {self.id} disappeared')
        state = p.me.get(199 + slot*3, 0)
        complete = True
        for entry, (i, required) in (self.kills | self.items).items():
            actual = state >> (6*i) & 63
            check(actual == self.counts[entry],
                  f'quest={self.id} entry={entry} log={actual} expected={self.counts[entry]}')
            complete &= actual == required
        check(bool(state & (1 << 24)) == complete,
              f'quest={self.id} expected complete={complete}, state={state:#x}')
        return complete

    def credit(self, p, guid, entry, packets):
        expected = []
        if entry in self.kills:
            _, required = self.kills[entry]
            self.counts[entry] += 1
            expected.append((self.id, entry, self.counts[entry], required, guid))
        awards = [unpack_from('<IIIIQ', b) for op, b in packets if op == 0x199 and u32(b) == self.id]
        check(awards == expected, f'kill updates={awards}, expected={expected}')
        gains = []
        for item, (_, required) in self.items.items():
            count = min(p.count(item), required)
            if count > self.counts[item]:
                gains.append((item, count - self.counts[item]))
            self.counts[item] = count
        updates = [unpack_from('<II', b) for op, b in packets if op == 0x19a]
        check(sorted(updates) == sorted(gains), f'item updates={updates}, bag gains={gains}')
        self.verify(p)


def target(p, quest, ground, first, refused):
    deadline = time.monotonic() + 360
    eligible = {}
    while True:
        units = visible(p)
        # GAMEOBJECT_TYPE_TRAP includes the damaging part of a campfire.
        traps = [p.points[g] for g, kind in p.types.items()
                 if kind == 5 and g in p.points and p.fields[g].get(21) == 6]
        wanted = {e for e, (_, n) in quest.kills.items() if quest.counts[e] < n}
        for g in units:
            f = p.fields.get(g, {})
            if g in refused or not f.get(34) or abs(f[34] - p.me[34]) > 2:
                continue
            if f.get(147) or f.get(143, 0) & 4 or math.dist(p.points[g], ground) > 280:
                continue
            if f.get(35) == FRIENDLY or f.get(46, 0) & UNAVAILABLE or f[22] != f[28]:
                continue
            if any(math.dist(p.points[g], trap) < 14 for trap in traps):
                continue
            entry = f[3]
            if wanted and entry not in wanted and not first:
                continue
            if entry not in eligible:
                body = p.request(0x60, pack('<IQ', entry, g), 0x61, pack('<I', entry))
                kind = u32(body, after_strings(body, 4, 5) + 4)
                words = body[4:].split(b'\0', 1)[0].lower().split()
                eligible[entry] = kind != 8 and (first or not quest.items or any(w in quest.text for w in words))
            if eligible[entry] and g in p.points:
                p.approach(g)
                # The creature can finish another movement while we run to its last position.
                if g in p.points and math.dist(p.point, p.points[g]) > 3:
                    p.approach(g)
                now = p.fields.get(g, {})
                if now.get(22) == f[28] and not now.get(143, 0) & 4:
                    return g
                break
        else:
            check(time.monotonic() < deadline,
                  f'no enemy for quest={quest.id} wanted={wanted} refused={refused}, {scene(p)}')
            if math.dist(p.point, ground) > 20:
                p.move(ground)
            else:
                time.sleep(2)
                p.collect()


def attack(p, guid, flags):
    entry = p.fields[guid][3]
    health = p.fields[guid][22]
    last_hit = time.monotonic()
    while health:
        op, _ = p.receive()
        check(p.me.get(22), f'died fighting entry={entry}')
        if guid not in p.fields:
            raise ValueError(f'lost sight of entry={entry}, {scene(p)}')
        current = p.fields[guid].get(143, 0)
        if flags[-1] != current:
            flags.append(current)
        if health != p.fields[guid][22]:
            health = p.fields[guid][22]
            last_hit = time.monotonic()
        idle = time.monotonic() - last_hit
        distance = math.dist(p.point, p.points[guid])
        if idle >= 20:
            raise ValueError(f'entry={entry} health={health}, no hit for 20s, '
                             f'player={p.point} target={p.points[guid]}, {scene(p)}')
        # Repeated range errors are suppressed until the swing state changes.
        if health and (distance > 3 or op in (0x145, 0x146) or (idle > 6 and distance > 1)):
            check(distance < 100, f'entry={entry} moved to {p.points[guid]} from {p.point}')
            fraction = min(1, 5 / max(distance, 0.01))
            p.move(tuple(a + (b - a) * fraction for a, b in zip(p.point, p.points[guid])))
    p.collect()


def service(p, flag, role, meeting):
    guid = p.nearest(npc_flag=flag)
    if not guid:
        p.move(meeting)
        guid = p.nearest(npc_flag=flag)
    check(guid, f'no {role} (flag {flag}), {scene(p)}')
    p.approach(guid)
    return guid


def progress(p):
    return p.me[34], p.me.get(716, 0), p.me[717]


def xp_gain(p, before, packets, guid, levels):
    level, xp, cap = before
    levels.extend(unpack_from('<II', b) for op, b in packets if op == 0x1d4)
    logs = [u32(b, 8) for op, b in packets if op == 0x1d0 and b.startswith(pack('<Q', guid))]
    change = p.me.get(716, 0) - xp + (p.me[34] - level) * cap
    check(change > 0 and logs == [change], f'XP change={change} log={logs}')
    return change


def reward(p, giver, quest, levels):
    check(quest.verify(p), f'quest {quest.id} incomplete')
    pair = pack('<QI', giver, quest.id)
    p.send(0x18a, pair)
    packets = p.collect()
    if any(op == 0x18b and b.startswith(pair) for op, b in packets):
        p.send(0x18c, pair)
        packets = p.collect()
    offer = next((b for op, b in packets if op == 0x18d and b.startswith(pair)), None)
    check(offer, f'no reward offer quest={quest.id} giver={giver}')
    offset = after_strings(offer, 12, 2)
    offset += 8 + u32(offer, offset + 4)*8
    items = Counter()
    for choice in (True, False):
        count = u32(offer, offset)
        offset += 4
        for i in range(count):
            entry, quantity = unpack_from('<II', offer, offset)
            if not choice or i == 0:
                items[entry] += quantity
            offset += 12
    money = u32(offer, offset)
    check(money == quest.money and items == quest.rewards,
          f'query={quest.money}, {quest.rewards} offer={money}, {items}')
    before = {entry: p.count(entry) for entry in items}
    copper, xp = p.me.get(1176, 0), progress(p)
    p.send(0x18e, pair + pack('<I', 0))
    packets = p.collect()
    popup = [unpack_from('<II', b, 8) for op, b in packets if op == 0x191 and u32(b) == quest.id]
    check(len(popup) == 1 and p.quest_slot(quest.id) is None,
          f'quest={quest.id} popup={popup} slot={p.quest_slot(quest.id)}')
    gained = xp_gain(p, xp, packets, 0, levels)
    delta = p.me.get(1176, 0) - copper
    check(popup == [(gained, money)] and delta == money,
          f'popup={popup}, XP +{gained} copper +{delta}, offered={money}')
    for entry, count in items.items():
        check(p.count(entry) - before[entry] == count, f'missing reward {entry} x{count}')
    return items, f'quest={quest.id} removed, XP +{gained}, copper +{money}, items={dict(items)}'


def followup(p, giver, quest):
    status = statuses(p).get(giver)
    check(status == 5, f'expected follow-up at {p.fields[giver][3]}, status={status}, {scene(p)}')
    menu = offers(p, giver)
    new = [q for q in menu if q not in quest.menu]
    check(quest.next in new if quest.next else new,
          f'quest={quest.id} next={quest.next}, old={quest.menu}, now={menu}')
    return menu, new


def trainer_list(p, trainer):
    key = pack('<Q', trainer)
    p.send(0x1b0, key)
    body = next((b for op, b in p.collect() if op == 0x1b1 and b.startswith(key)), None)
    check(body and u32(body, 8) == 0, f'no Warrior list from entry={p.fields[trainer][3]}, {scene(p)}')
    rows = (unpack_from('<IBI8xB', body, 16 + 38*i) for i in range(u32(body, 12)))
    return {spell: (state, cost, level) for spell, state, cost, level in rows if spell}


def item_info(p, item):
    entry = p.fields[item][3]
    body = p.request(0x56, pack('<IQ', entry, item), 0x58, pack('<I', entry))
    return unpack_from('<II', body, after_strings(body, 12, 4) + 16)


def play(walk, name, race, world, zone, meeting, ground, created):
    p = walk.player
    drops = Counter()
    levels = []
    kills = []
    quest = None
    rewards = {}
    learned = []
    initial_health = None

    def enter():
        nonlocal meeting, initial_health
        p.logon()
        p.guid = None
        try:
            p.create(race, 1)
        finally:
            if p.guid is not None:
                created[p.name] = p.guid
        p.enter()
        check(p.map == world, f'login map={p.map}')
        meeting = meeting or p.point
        # The roster has zone zero until the first World Session.
        p.logon()
        identity = p.roster()[p.name]
        check(identity[:4] == p.identity[:4] and identity[4:6] == (zone, world),
              f'roster race/class/level/zone/map={identity[1:6]}')
        result = p.enter()
        p.world.socket.settimeout(45)
        initial_health = p.me[28]
        check(p.map == world and p.me[34] == 1, result)
        return f'zone={zone}, {result}'

    def accept():
        nonlocal quest
        icons = statuses(p)
        giver = next((g for g, status in icons.items() if status == 5), None)
        check(giver, f'no available quest, statuses={icons}, {scene(p)}')
        p.approach(giver)
        menu = offers(p, giver)
        check(menu, f'no offers from entry={p.fields[giver][3]}')
        quest = Quest(p, giver, menu, menu[0])
        return f'giver={p.fields[giver][3]} quest={quest.id} in log, kills={quest.kills} items={quest.items}'

    def delivery():
        nonlocal quest
        icons = statuses(p)
        if 7 not in icons.values():
            p.move(meeting)
            icons = statuses(p)
        giver = next((g for g, status in icons.items() if status == 7), None)
        check(giver, f'no turn-in for {quest.id}, statuses={icons}, {scene(p)}')
        p.approach(giver)
        _, result = reward(p, giver, quest, levels)
        menu, new = followup(p, giver, quest)
        quest = Quest(p, giver, menu, quest.next or new[0])
        check(quest.kills or quest.items, f'expected kill or collection quest, got {quest.id}')
        return f'{result}, accepted follow-up={quest.id}, kills={quest.kills} items={quest.items}'

    def fight():
        while p.me[22] < p.me[28] * .8:
            check(p.me[22], 'dead before pull')
            p.receive()
        refused = []
        while True:
            guid = target(p, quest, ground, not kills, refused)
            entry = p.fields[guid][3]
            level = p.fields[guid][34]
            before = progress(p)
            start = len(p.events)
            flags = [p.fields[guid].get(143, 0)]
            p.target(guid)
            p.send(0x141, pack('<Q', guid))
            packets = p.collect()
            if (0x143, pack('<QQ', p.guid, guid)) in packets:
                break
            # A creature returning home silently refuses AttackSwing.
            refused.append(guid)
            check(len(refused) < 4 and guid in p.fields and p.fields[guid].get(22) == p.fields[guid][28]
                  and not any(op in (0x144, 0x1d0, 0x199) for op, _ in packets),
                  f'no attack start, entry={entry} guid={guid:#x} flags={flags} refused={refused}')
        evidence = f'entry={entry} level={level} guid={guid:#x}'
        if refused:
            evidence += f' refused before attack={refused}'
        try:
            if any(op in (0x145, 0x146) for op, _ in packets):
                p.move(p.points[guid])
            attack(p, guid, flags)
            gained = xp_gain(p, before, p.events[start:], guid, levels)
            if p.fields[guid].get(143, 0) & 1 and (not drops or quest.items or len(p.bags()) < 13):
                _, items = p.loot(guid)
                for _, item, count in items:
                    drops[item] += count
            quest.credit(p, guid, entry, p.events[start:])
        except (ValueError, TimeoutError) as error:
            raise ValueError(f'{evidence} dynamic flags={flags}, {error}') from error
        kills.append(f'{evidence} dynamic flags={flags} XP +{gained}')

    def first_kill():
        fight()
        return f'{kills}, bag entries={sorted(drops)}, credit={dict(quest.counts)}'

    def finish():
        start = len(kills)
        while not quest.verify(p):
            check(len(kills) < 50, f'no completion in 50 kills, counts={quest.counts}')
            fight()
        return f'quest={quest.id} complete, credit={dict(quest.counts)}, kills={kills[start:]}'

    def loot():
        check(drops, f'no bag loot in {len(kills)} kills, {kills}')
        return f'bag gains verified on pickup={dict(drops)}'

    def turn_in():
        nonlocal rewards
        if quest.giver not in p.points:
            p.move(quest.point)
        p.approach(quest.giver)
        rewards, result = reward(p, quest.giver, quest, levels)
        return result

    def next_quest():
        _, new = followup(p, quest.giver, quest)
        return f'giver={p.fields[quest.giver][3]} new quests={new}'

    def level():
        check(p.me[34] == 2 and len(levels) == 1 and levels[0][0] == 2 and levels[0][1] > 0
              and p.me[28] - initial_health == levels[0][1],
              f'level={p.me[34]}, SMSG_LEVELUP_INFO={levels}, max health={initial_health}->{p.me[28]}')
        return f'SMSG_LEVELUP_INFO={levels}, max health={initial_health}->{p.me[28]}'

    def equip():
        for slot, item in p.bags().items():
            if p.fields[item][3] not in rewards:
                continue
            _, kind = item_info(p, item)
            if kind:
                result = p.equip(slot)
                expected = {13: 15, 16: 14, 17: 15, 20: 4, 21: 15, 22: 16}.get(kind, kind - 1)
                check(p.slot(expected) == item, f'{result}, expected slot={expected}')
                return result
        return f'skipped, no wearable reward among {dict(rewards)}'

    def sell():
        vendor = service(p, 4, 'vendor', meeting)
        sales = []
        for item in p.bags().values():
            entry = p.fields[item][3]
            count = min(drops[entry], p.fields[item][14])
            if count and entry not in quest.items and item_info(p, item)[0]:
                sales.append(p.sell(vendor, item, count))
                drops[entry] -= count
        return ', '.join(sales) or f'skipped, no sellable drop among {sorted(drops)}'

    def train():
        trainer = service(p, 16, 'Warrior trainer', meeting)
        rows = trainer_list(p, trainer)
        check(any(state in (0, 1) and 1 <= level <= 60 for state, _, level in rows.values()),
              f'no Warrior lesson among {rows}')
        check(p.me[34] == 2, f'expected level 2 at trainer, got {p.me[34]}')
        before = p.me.get(1176, 0)
        options = [(cost, spell) for spell, (state, cost, level) in rows.items()
                   if state == 0 and level <= 2 and cost <= before]
        if not options:
            return f'skipped purchase, copper={before} offers={rows}'
        cost, spell = min(options)
        pair = pack('<QI', trainer, spell)
        p.send(0x1b2, pair)
        packets = p.collect()
        learned.extend(u32(b) for op, b in packets if op == 0x12b)
        after = trainer_list(p, trainer)
        left = p.me.get(1176, 0)
        result = f'offer={spell}, cost={cost}, copper={before}->{left}, learned={learned}'
        check(packets.count((0x1b3, pair)) == 1 and len(learned) == 1
              and after.get(spell, (None,))[0] == 2 and left == before - cost, result)
        return result

    def reconnect():
        saved = progress(p)[:2]
        p.logout()
        p.logon()
        identity = p.roster().get(p.name)
        check(identity and identity[:6] == (*p.identity[:3], 2, zone, world),
              f'roster={identity}, expected level=2 zone={zone} map={world}')
        p.enter()
        after = progress(p)[:2]
        check(p.map == world and saved == after and after[0] == 2,
              f'map={p.map}, before={saved} after={after}')
        body = p.packets(0x12a)[-1]
        known = {unpack_from('<H', body, 3 + 4*i)[0] for i in range(unpack_from('<H', body, 1)[0])}
        check(set(learned) <= known, f'missing learned spells {set(learned) - known}')
        return f'level={after[0]} zone={zone} XP={after[1]} retained spells={learned}'

    def step(key, expected, action, needs='enter', timeout=90):
        walk.step(name + '_' + key, expected, action,
                  needs=[name + '_' + needs] if needs else [], timeout=timeout)

    step('enter', f'level 1 Warrior, map={world} zone={zone}', enter, None)
    step('quest', 'accept an available quest into the log', accept)
    prerequisite = 'quest'
    if quest and not quest.kills and not quest.items:
        step('delivery', 'deliver introduction and accept its follow-up', delivery, 'quest')
        prerequisite = 'delivery'
    step('kill', 'kill within two levels and matching XP', first_kill, prerequisite, 600)
    step('credit', 'all objective updates and completion bit', finish, 'kill', 2400)
    step('loot', 'at least one dropped item reached the bags', loot, 'credit')
    step('reward', 'offer, payout, XP and quest removal', turn_in, 'credit', 150)
    step('followup', 'new quest at the turn-in NPC', next_quest, 'reward')
    step('level', 'level 2 packet and higher max health', level)
    step('equip', 'wear the reward in its equipment slot', equip, 'reward')
    step('sell', 'sell drops at their quoted prices', sell, 'loot')
    step('trainer', 'Warrior list and affordable lesson', train)
    step('relogin', 'same Character, level 2, zone, XP and spells', reconnect)


def run(walk):
    p = walk.player
    created = {}

    def cleanup():
        if p.world and p.guid in created.values() and p.guid in p.fields:
            try:
                p.logout()
            except (OSError, ValueError):
                p.close()
        p.logon()
        roster = p.roster()
        for name, guid in created.items():
            if name in roster and roster[name][0] == guid:
                p.request(0x38, pack('<Q', guid), 0x3c)
        remaining = set(created.values()).intersection(row[0] for row in p.roster().values())
        # A dropped connection can keep a body in the world for two minutes.
        if remaining:
            for guid in remaining:
                p.guid = guid
                p.enter()
                while p.me.get(46, 0) & 0x80000:
                    p.receive()
                p.logout()
                p.logon()
                p.request(0x38, pack('<Q', guid), 0x3c)
            remaining.intersection_update(row[0] for row in p.roster().values())
        check(not remaining, f'failed to delete {len(remaining)} created Characters')
        return f'removed {len(created)} created Characters'

    try:
        for name, start in STARTS.items():
            play(walk, name, *start, created)
    finally:
        walk.step('cleanup', 'all created Characters removed', cleanup, timeout=150)
