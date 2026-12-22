"""Play a fresh Warrior of each race using the visible world and NPC menus."""

from collections import Counter
import math
from struct import pack, unpack_from
import time

from walk_client import check
from walk_wire import u32


FRIENDLY = 35  # FactionTemplate.dbc
UNAVAILABLE = 0x0208018a  # Not selectable, in combat, immune, not attackable, player controlled or spawning.

# Race, map, zone, meeting point for services outside the initial view.
STARTS = {
    'human': (1, 0, 12, None),
    'dwarf': (3, 0, 1, (-6117, 390, 395)),
    'gnome': (7, 0, 1, (-6117, 390, 395)),
    'night_elf': (4, 1, 141, (10430, 790, 1335)),
    'orc': (2, 1, 14, None),
    'troll': (8, 1, 14, None),
    'tauren': (6, 1, 215, None),
    'undead': (5, 0, 85, (1815, 1600, 96)),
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


def offer(p, giver):
    op, body = p.gossip(giver)
    if op == 0x188:
        return u32(body, 8)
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
    for _ in range(count):
        if u32(body, offset + 4) == 5:
            return u32(body, offset)
        offset = after_strings(body, offset + 12, 1)
    raise ValueError(f'no available quest in {count} menu entries from {p.fields[giver][3]}')


def objectives(p, quest):
    key = pack('<I', quest)
    body = p.request(0x5c, key, 0x5d, key)
    offset = after_strings(body, 156, 4)
    targets = {}
    for i in range(4):
        entry, required = unpack_from('<II', body, offset + i*16)
        if entry and required and not entry & 0x80000000:
            targets[entry] = (i, required)
    return targets


def target(p, targets, meeting):
    deadline = time.monotonic() + 60
    kinds = {}
    scouted = False
    while True:
        units = visible(p)
        guards = [p.points[g] for g in units if p.fields[g][34] > 10 and p.fields[g].get(46, 0) & 0x1000]
        candidates = sorted(units, key=lambda g: (
            p.fields[g][3] not in targets,
            any(math.dist(p.points[g], guard) < 25 for guard in guards),
        ))
        for g in candidates:
            f = p.fields.get(g, {})
            if f.get(34) != p.me[34] or f.get(147) or f.get(143, 0) & 4:
                continue
            if f.get(35) == FRIENDLY or f.get(46, 0) & UNAVAILABLE or f[22] != f[28]:
                continue
            entry = f[3]
            if entry not in kinds:
                body = p.request(0x60, pack('<IQ', entry, g), 0x61, pack('<I', entry))
                kinds[entry] = u32(body, after_strings(body, 4, 5) + 4)
            if kinds[entry] != 8 and g in p.points:  # Exclude critters.
                return g
        if not scouted and math.dist(p.point, meeting) > 100:
            p.move(meeting)
            scouted = True
            continue
        if not scouted:
            nearby = next((g for g in visible(p) if p.fields[g][34] == p.me[34] + 1
                           and not p.fields[g].get(147) and not p.fields[g].get(46)), None)
            if nearby:
                p.approach(nearby)
                scouted = True
                continue
        check(time.monotonic() < deadline, f'no level {p.me[34]} enemy, {scene(p)}')
        time.sleep(1)
        p.collect()


def attack(p, guid):
    entry = p.fields[guid][3]
    p.target(guid)
    p.send(0x141, pack('<Q', guid))
    health = p.fields[guid][22]
    last_hit = time.monotonic()
    while health:
        op, _ = p.receive()
        check(p.me.get(22), f'died fighting entry={entry}')
        if guid not in p.fields:
            raise ValueError(f'lost sight of entry={entry}, {scene(p)}')
        if health != p.fields[guid][22]:
            health = p.fields[guid][22]
            last_hit = time.monotonic()
        idle = time.monotonic() - last_hit
        if idle >= 20:
            raise ValueError(f'entry={entry} health={health}, no hit for 20s, {scene(p)}')
        if health and (op in (0x145, 0x146) or (idle > 6 and math.dist(p.point, p.points[guid]) > 1)):
            check(math.dist(p.point, p.points[guid]) < 100,
                  f'entry={entry} moved from melee to {p.points[guid]} near {p.point}')
            p.move(p.points[guid])
    p.collect()
    check(pack('<QQ', p.guid, guid) in p.packets(0x143), f'no attack start for entry={entry}')


def service(p, flag, role, meeting):
    guid = p.nearest(npc_flag=flag)
    if not guid:
        p.move(meeting)
        guid = p.nearest(npc_flag=flag)
    check(guid, f'no {role} (flag {flag}), {scene(p)}')
    p.approach(guid)
    return guid


def play(walk, name, race, world, zone, meeting, created):
    p = walk.player
    targets = {}
    drops = []
    credit = None
    quest = None

    def enter():
        nonlocal meeting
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
        check(p.map == world and p.me[34] == 1, result)
        return f'zone={zone}, {result}'

    def accept():
        nonlocal quest
        givers = [g for g in visible(p) if p.fields[g].get(147, 0) & 2]
        for g in givers:
            p.send(0x182, pack('<Q', g))
        statuses = {unpack_from('<Q', b)[0]: u32(b, 8)
                    for op, b in p.collect() if op == 0x183}
        giver = next((g for g in givers if statuses.get(g) == 5), None)
        check(giver, f'no available quest, statuses={statuses}, {scene(p)}')
        p.approach(giver)
        offered = offer(p, giver)
        result = p.accept(giver, offered)
        targets.update(objectives(p, offered))
        quest = offered
        return f'giver={p.fields[giver][3]}, {result}, kill targets={targets}'

    def fight():
        nonlocal credit
        for attempt in range(1, 7):
            guid = target(p, targets, meeting)
            entry = p.fields[guid][3]
            p.approach(guid)
            before = p.me.get(716, 0)
            start = len(p.events)
            attack(p, guid)
            packets = p.events[start:]
            if credit is None and entry in targets:
                index, required = targets[entry]
                slot = p.quest_slot(quest)
                state = p.me.get(199 + slot*3, 0) >> (6*index) & 63
                awards = [unpack_from('<IIIIQ', b) for op, b in packets
                          if op == 0x199 and u32(b) == quest]
                credit = awards, (quest, entry, 1, required, guid), state
            change = p.me.get(716, 0) - before
            logs = [u32(b, 8) for op, b in packets if op == 0x1d0 and b.startswith(pack('<Q', guid))]
            check(change > 0 and logs == [change], f'entry={entry} XP change={change} log={logs}')
            if p.fields[guid].get(143, 0) & 1:
                _, items = p.loot(guid)
                drops.extend(item for _, item, _ in items)
                if drops:
                    return f'kills={attempt}, entry={entry} XP +{change}, bag entries={drops}'
        raise ValueError('no bag loot in six kills')

    def check_credit():
        if credit is None:
            return f'skipped, no matching level-one kill for quest={quest}, targets={targets}'
        awards, expected, state = credit
        check(awards == [expected] and state == 1,
              f'expected={expected} SMSG_QUESTUPDATE_ADD_KILL={awards}, log={state}')
        return f'quest={quest}, entry={expected[1]}, credit 1/{expected[3]}'

    def sell():
        vendor = service(p, 4, 'vendor', meeting)
        for entry in drops:
            item = next(g for g in p.bags().values() if p.fields[g][3] == entry)
            body = p.request(0x56, pack('<IQ', entry, item), 0x58, pack('<I', entry))
            if u32(body, after_strings(body, 12, 4) + 16):
                return p.sell(vendor, item)
        return f'skipped, no sellable drop among {drops}'

    def train():
        trainer = service(p, 16, 'Warrior trainer', meeting)
        key = pack('<Q', trainer)
        p.send(0x1b0, key)
        body = next((b for op, b in p.collect() if op == 0x1b1 and b.startswith(key)), None)
        check(body, f'no trainer list from entry={p.fields[trainer][3]}, {scene(p)}')
        count = u32(body, 12)
        for i in range(count):
            spell, state, level = unpack_from('<IB12xB', body, 16 + 38*i)
            if u32(body, 8) == 0 and spell and state in (0, 1) and 1 <= level <= 60:
                return f'trainer={p.fields[trainer][3]} offers={count}, spell={spell} level={level}'
        raise ValueError(f'no Warrior spell in {count} offers, {scene(p)}')

    def reconnect():
        progress = p.me[34], p.me.get(716, 0)
        p.logout()
        p.logon()
        identity = p.roster().get(p.name)
        check(identity and identity[:6] == (*p.identity[:3], progress[0], zone, world),
              f'roster={identity}, expected level={progress[0]} zone={zone} map={world}')
        p.enter()
        after = p.me[34], p.me.get(716, 0)
        check(p.map == world and progress == after, f'map={p.map}, before={progress} after={after}')
        return f'level={after[0]} zone={zone} XP={after[1]}'

    start = name + '_enter'
    walk.step(start, f'level 1 Warrior, map={world} zone={zone}', enter)
    walk.step(name + '_quest', 'accept an available quest into the log', accept, needs=[start])
    walk.step(name + '_kill', 'same-level kill, XP and bag loot', fight, needs=[start], timeout=300)
    walk.step(name + '_credit', 'one credit for a matching objective', check_credit,
              needs=[name + '_quest', name + '_kill'])
    walk.step(name + '_sell', 'sell one drop at its quoted price', sell, needs=[name + '_kill'], timeout=90)
    walk.step(name + '_trainer', 'Warrior lesson at a reachable level', train, needs=[start], timeout=90)
    walk.step(name + '_relogin', 'same Character, level, zone and XP', reconnect, needs=[start], timeout=50)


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
        check(not remaining, f'failed to delete {len(remaining)} created Characters')
        return f'removed {len(created)} created Characters'

    try:
        for name, start in STARTS.items():
            play(walk, name, *start, created)
    finally:
        walk.step('cleanup', 'all created Characters removed', cleanup, timeout=60)
