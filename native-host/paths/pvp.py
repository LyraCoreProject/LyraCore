"""Duel in Coldridge, fight in the Valley of Trials, then queue for Warsong Gulch.

Use eight dedicated clients for four per side. The first three also make
fresh warriors for the outdoor fights. Enable GM commands for travel and
levels, leaving GM mode off. To check rollover on the next UTC day, rerun
with WALK_PVP_ROLLOVER set to the token in the kill observation.
To reuse warriors already at the battlemasters, set WALK_PVP_TEAMS to
their comma-separated GUIDs in Account order.
"""

import math
import os
from struct import pack, unpack_from
import time

from headless import cast
from walk_client import check
from walk_wire import u32


def enter(p, race):
    p.logon()
    p.create(race=race)
    p.enter()
    return f'warrior race={race} map={p.map} health={p.me[22]}'


def command(p, text):
    replies = p.chat(text, 7 if p.identity[1] == 3 else 1)
    check(not any(b'permission denied' in b for b in replies), f'{text} requires GM permission')


def arrival(p, packets):
    # World.collect acknowledges both kinds of transfer. Only login sets Client.point.
    for op, body in packets:
        if op == 0x3e:
            p.map = u32(body)
            p.point = unpack_from('<fff', body, 4)
        elif op == 0xc7:
            p.point = unpack_from('<fff', body, 1 + body[0].bit_count() + 12)
    check(any(op in (0x3e, 0xc7) for op, _ in packets), 'missing teleport')


def teleport(p, destination):
    start = len(p.events)
    command(p, f'.tele {destination}')
    arrival(p, p.events[start:])


def rewards(p):
    return (p.me[34], p.me.get(716, 0), p.me.get(1176, 0), p.standing.copy(),
            {g: p.fields[g][14] for g in p.bags().values()},
            tuple(p.me.get(i, 0) for i in range(1250, 1260)))


def challenge(a, b):
    a.collect()
    a.approach(b.guid)
    a.target(b.guid)
    a.send(0x12e, cast(7266, b.guid))
    a.collect()
    b.collect()
    requests = b.packets(0x167)
    check(len(requests) == 1, f'duel requests={len(requests)}, cast={[m.hex() for m in a.packets(0x130)]}')
    flag, caster = unpack_from('<QQ', requests[0])
    check(caster == a.guid and flag, 'wrong challenger or missing arbiter')
    for p in (a, b):
        check(p.packets(0x167) == requests and p.types.get(flag) == 5, 'duel flag or invitation missing')
        check(p.me.get(188, 0) | p.me.get(189, 0) << 32 == flag, 'wrong duel arbiter')
    return flag


def accept(a, b):
    flag = challenge(a, b)
    b.send(0x16c, pack('<Q', flag))
    for p in (b, a):
        p.collect()
        check(p.packets(0x2b7) == [pack('<I', 3000)], 'missing three-second countdown')
        while not all(p.fields[g].get(196) for g in (a.guid, b.guid)):
            p.receive()
        teams = [p.fields[g].get(196) for g in (a.guid, b.guid)]
        check(teams == [2, 1], f'duel teams={teams}')
    return flag


def completed(a, b, flag, reason=None):
    winners = [] if reason is None else [bytes([reason]) + f'{a.name}\0{b.name}\0'.encode()]
    for p in (a, b):
        p.collect()
        check(p.packets(0x16a) == [bytes([reason is not None])] and p.packets(0x16b) == winners,
              f'completion={p.packets(0x16a)} winners={p.packets(0x16b)}')
        check(flag not in p.types and not any(p.me.get(i) for i in (188, 189, 196)),
              'duel arbiter or team remains')


def duels(walk, a, b):
    def decline():
        flag = challenge(a, b)
        b.send(0x16d, pack('<Q', flag))
        b.collect()
        completed(a, b, flag)
        return 'both invitations cleared, no winner'

    def fight():
        before = [rewards(p) for p in (a, b)]
        flag = accept(a, b)
        a.send(0x141, pack('<Q', b.guid))
        a.wait(0x16a)
        completed(a, b, flag, 0)
        check(pack('<QQ', a.guid, b.guid) in a.packets(0x143), 'attack never started')
        check(b.me.get(22) == 1, f'loser health={b.me.get(22)}')
        check(before == [rewards(p) for p in (a, b)] and not any(p.packets(0x28c) for p in (a, b)),
              'duel changed level, XP, copper, standing, bags or honor')
        return 'teams 2/1, one win, loser at 1 HP, no rewards'

    def flee():
        flag = accept(a, b)
        x, y, z = b.point
        b.move((x + 82, y, z))
        if not b.packets(0x168):
            b.wait(0x168)
        if not b.packets(0x16a):
            b.wait(0x16a)
        completed(a, b, flag, 1)
        return 'out-of-bounds warning, one win by flight'

    walk.step('duelists', 'two dwarves enter Coldridge', lambda: (enter(a, 3), enter(b, 3)))
    walk.step('decline', 'decline a challenge without a winner', decline, needs=['duelists'])
    walk.step('duel', 'accept, fight to 1 HP, no award', fight, needs=['duelists'], timeout=120)
    walk.step('flee', 'leaving the duel area ends the duel', flee, needs=['duelists'], timeout=50)


def open_world(walk, a, h):
    def meet():
        # Level 55 guards cover the teleport destination.
        h.move((-690, -4318, 47))
        command(a, '.god on')
        try:
            teleport(a, 'valley')
            a.move(h.point)
        finally:
            command(a, '.god off')
        h.collect()
        check(a.map == h.map and a.guid in h.fields and h.guid in a.fields, 'opponents not visible')
        a.approach(h.guid)
        return 'both opponents visible in the Valley of Trials'

    def flag():
        for p in (a, h):
            p.send(0x253, b'\1')
            p.collect()
            check(p.me.get(190, 0) & 512 and p.me[46] & 4096,
                  f'player flags={p.me.get(190, 0):#x}, unit flags={p.me[46]:#x}')
        return 'both players requested PvP and both units flagged'

    def kill():
        a.attack_until_dead(h.guid)
        h.collect()
        check(not h.me[22], f'victim health={h.me[22]}')
        a.send(0x141, pack('<Q', h.guid))
        a.collect()
        credits = [unpack_from('<iQI', b) for b in a.packets(0x28c)]
        check(len(credits) == 1 and credits[0][1] == h.guid and credits[0][0] > 0,
              f'PvP credits={credits}')
        honor = credits[0][0]
        counters = [a.me.get(i, 0) for i in (1250, 1253, 1254, 1255)]
        check(counters == [1, 1, honor, 1], f'today/week/honor/lifetime={counters}, credit={honor}')
        day = u32(a.request(0x1ce, b'', 0x1cf)) // 86400
        return f'one kill today, this week and lifetime, +{honor} honor after replay, token={a.guid}/{day}/{honor}'

    walk.step('opponent', 'orc enters the Valley of Trials', lambda: enter(h, 2))
    walk.step('meet', 'opposite factions in melee range', meet,
              needs=['duelists', 'opponent'], assisted=True, timeout=60)
    walk.step('flag', 'both enable PvP', flag, needs=['meet'])
    walk.step('kill', 'one honorable kill even after attacking the corpse', kill, needs=['flag'], timeout=120)


def rollover(p, token):
    guid, day, honor = map(int, token.split('/'))
    p.logon()
    check(any(row[0] == guid for row in p.roster().values()), 'previous killer missing')
    p.guid = guid
    p.enter()
    today = u32(p.request(0x1ce, b'', 0x1cf)) // 86400
    check(today == day + 1, f'kill day={day}, current UTC day={today}')
    counters = [p.me.get(i, 0) for i in (1250, 1251, 1257, 1255)]
    check(counters == [0, 1, honor, 1], f'today/yesterday/yesterday honor/lifetime={counters}')
    return f'one lifetime kill, yesterday +{honor}, today empty'


WARSONG, ARATHI = 489, 529
MASTERS = {WARSONG: (14982, 3890), ARATHI: (857, 15006)}


def run_together(players, end):
    start = players[0].point
    distance = math.dist(start, end)
    steps = math.ceil(distance / 14)
    angle = math.atan2(end[1] - start[1], end[0] - start[0])
    for i in range(steps + 1):
        if i:
            time.sleep(distance / steps / 60)
        xyz = tuple(a + (b - a) * i / steps for a, b in zip(start, end))
        stamp = int(time.monotonic() * 1000) & 0xffffffff
        for p in players:
            p.send(0xb5 if not i else 0xb7 if i == steps else 0xee,
                   pack('<IIffffI', int(i < steps), stamp, *xyz, angle, 0))
            p.point = xyz
    for p in players:
        p.collect()
        check(p.me[22], 'died en route to battlemaster')


def capitals(teams, existing=None):
    for side, players in enumerate(teams):
        for p in players:
            race = (3, 2)[side]
            if existing:
                p.logon()
                p.guid = existing[p]
                p.identity = next((row for row in p.roster().values() if row[0] == p.guid), None)
                check(p.identity and p.identity[1:3] == (race, 1), f'expected race {race} warrior')
                p.enter()
                check(p.me[22] and p.nearest(MASTERS[WARSONG][side], 0x800),
                      'expected a living warrior at the battlemaster')
            else:
                enter(p, race)
            p.world.socket.settimeout(35)
            command(p, '.level 10')
            check(p.me[34] == 10, f'level={p.me[34]}')
            if not existing:
                command(p, '.speed 10')
                if side == 0:
                    teleport(p, 'ironforge')
        if existing:
            continue
        route = [(-4970, -1000, 501), (-5037, -1271, 510)] if side == 0 else [
            (-300, -4500, 30), (250, -4730, 15), (950, -4480, 15), (1385, -4367, 26),
            (1565, -4420, 10), (1677, -4660, 49), (1990, -4793, 56)]
        for point in route:
            run_together(players, point)
        for p in players:
            command(p, '.speed 1')
    return f'Ironforge and Orgrimmar, {len(teams[0])} vs {len(teams[1])} at level 10'


def statuses(p, bg, status):
    return [b for b in p.packets(0x2d4) if u32(b, 4) == bg and u32(b, 13) == status]


def queue(teams, bg, origins):
    masters = {}
    for side, players in enumerate(teams):
        entry = MASTERS[bg][side]
        for p in players:
            if bg == ARATHI:
                command(p, '.level 20')
                check(p.me[34] == 20, f'level={p.me[34]}')
            deadline = time.monotonic() + 30
            while not (npc := p.nearest(entry, 0x800)):
                check(time.monotonic() < deadline, f'no living battlemaster {entry} near {p.point}')
                time.sleep(1)
                p.collect()
            p.approach(npc)
            p.send(0x2d7, pack('<Q', npc))
            p.collect()
            check(any(b.startswith(pack('<QI', npc, bg)) for b in p.packets(0x23d)),
                  f'battlemaster {entry} did not offer map {bg}')
            origins[p] = p.map, p.point
            masters[p] = npc
    for p, npc in masters.items():
        p.send(0x2ee, pack('<QIIB', npc, bg, 0, 0))
    for p in origins:
        p.collect()
        check(statuses(p, bg, 1), f'no queue status for map {bg}')
    return f'{len(origins)} queued at battlemasters {MASTERS[bg]}, map={bg}'


def invitations(players, bg):
    deadline = time.monotonic() + 30
    while True:
        for p in players:
            p.send(0x2d3)
        for p in players:
            p.collect()
        invites = [b for p in players if (b := statuses(p, bg, 2))]
        if len(invites) == len(players):
            instances = {u32(b[-1], 9) for b in invites}
            check(len(instances) == 1 and all(instances) and all(u32(b[-1], 17) for b in invites),
                  f'invited instances={instances}')
            return f'{len(players)} invites to instance {instances.pop()}'
        waiting = sum(bool(statuses(p, bg, 1)) for p in players)
        check(time.monotonic() < deadline, f'map={bg}, queued={waiting}, invited={len(invites)}')
        time.sleep(2)


def world_states(p):
    states = {}
    for body in p.packets(0x2c2):
        if u32(body) == p.map:
            count, = unpack_from('<H', body, 8)
            states.update(unpack_from('<Ii', body, 10 + i*8) for i in range(count))
    states.update(unpack_from('<Ii', b) for b in p.packets(0x2c3))
    return states


def port(teams, bg):
    for team in teams:
        for p in team:
            p.send(0x2d5, pack('<IB', bg, 1))
    for team in teams:
        for p in team:
            arrival(p, p.collect())
    for side, team in enumerate(teams):
        for p in team:
            p.collect()
            check(p.map == bg and statuses(p, bg, 3), f'entered map={p.map}, missing inside status')
            # Both maps have the Alliance start north of the Horde start.
            midpoint = 1220 if bg == WARSONG else 995
            check((p.point[0] > midpoint) == (side == 0), f'wrong base for side {side}, xyz={p.point}')
            states = world_states(p)
            a, h, maximum = (1581, 1582, 1601) if bg == WARSONG else (1776, 1777, 1780)
            check(states.get(a) == states.get(h) == 0 and states.get(maximum) == (3 if bg == WARSONG else 2000),
                  f'initial score={states.get(a)}-{states.get(h)}, maximum={states.get(maximum)}')
    return f'entered map {bg} on opposite sides, 0-0, {raids(teams)}'


def raids(teams):
    for team in teams:
        expected = {p.guid for p in team}
        for p in team:
            p.collect()
            rosters = p.packets(0x7d)
            check(rosters and rosters[-1][0] == 1, 'missing battleground raid')
            body = rosters[-1]
            members = {p.guid}
            offset = 6
            for _ in range(u32(body, 2)):
                offset = body.index(0, offset) + 1
                members.add(unpack_from('<Q', body, offset)[0])
                offset += 10
            check(members == expected, f'raid={members}, expected={expected}')
    return 'every raid roster contains exactly the same-faction teammates'


def gates(players):
    doors = {}
    for p in players:
        p.collect()
        doors[p] = [g for g in p.points if p.types.get(g) == 5 and not p.fields[g].get(21)
                    and p.fields[g].get(14) == 1 and math.dist(p.point, p.points[g]) < 100]

    while pack('<I', 3439) not in players[0].packets(0x2d2):
        time.sleep(2)
        for p in players:
            p.collect()
    for p in players:
        p.collect()
        check(doors[p], f'no closed gate near {p.point}')
        check(pack('<I', 3439) in p.packets(0x2d2)
              and any(g in p.fields and not p.fields[g].get(14) for g in doors[p]),
              'missing start sound or gate still closed')
    return 'both bases closed during preparation, open at start'


def scoreboard(p):
    body = p.request(0x2e0, b'', 0x2e0)
    winner = body[1] if body[0] else None
    offset = 1 + body[0]
    count = u32(body, offset)
    offset += 4
    rows = {}
    for _ in range(count):
        guid, _, kills, _, deaths, bonus, n = unpack_from('<Q6I', body, offset)
        check(n == 2, f'objective columns={n}')
        captures, returns = unpack_from('<II', body, offset + 32)
        rows[guid] = kills, deaths, bonus, captures, returns
        offset += 40
    check(offset == len(body) and len(rows) == count, 'malformed scoreboard or duplicate GUID')
    return winner, rows


def object_near(p, entry):
    return min((g for g in p.points if p.types.get(g) == 5 and p.fields[g].get(3) == entry),
               key=lambda g: math.dist(p.point, p.points[g]), default=None)


def use_flag(p, entry):
    flag = object_near(p, entry)
    check(flag, f'flag {entry} missing at {p.point}')
    p.approach(flag)
    p.send(0xb1, pack('<Q', flag))
    p.collect()


def cross_field(a, destination, players):
    # The Native Host closes an idle connection after 90 seconds.
    start = a.point
    for i in range(1, 5):
        a.move(tuple(x + (y - x) * i / 4 for x, y in zip(start, destination)))
        for p in players:
            if p != a:
                p.collect()


def pickup(a, players):
    cross_field(a, (916, 1434, 345), players)
    use_flag(a, 179831)
    states = world_states(a)
    check(states.get(1546) == 1 and states.get(2339) == 2 and 23333 in
          [a.me.get(i) for i in range(47, 95)], f'Horde flag state={states.get(1546)}, icon={states.get(2339)}')


def objectives(a, h, score, returned):
    winner, rows = scoreboard(a)
    check(winner == (1 if score == 3 else None), f'winner={winner}')
    check(rows[a.guid][3:] == (score, 0) and rows[h.guid][3:] == (0, returned)
          and sum(row[3] for row in rows.values()) == score, f'objective rows={rows}')
    return rows


def resurrect(a):
    a.send(0x15a)
    arrival(a, a.collect())
    guide = a.nearest(13116)
    check(a.map == WARSONG and a.me.get(190, 0) & 16 and guide and math.dist(a.point, a.points[guide]) < 20,
          f'ghost flags={a.me.get(190)}, guide={guide}, map={a.map}, xyz={a.point}')
    a.request(0x2e2, pack('<Q', guide), 0x2e4, pack('<Q', guide))
    a.send(0x2e3, pack('<Q', guide))
    while a.me.get(190, 0) & 16:
        time.sleep(1)
        a.collect()
    check(a.me[22] == a.me[28], f'health={a.me[22]}/{a.me[28]}')
    return 'released at Alliance spirit guide, resurrected at full health'


def leave(origins, bg):
    for p in origins:
        p.send(0x2e1, pack('<I', bg))
    for p, (world, point) in origins.items():
        arrival(p, p.collect())
        check(p.map == world and math.dist(p.point, point) < 1,
              f'returned to {p.map} {p.point}, expected {world} {point}')
    return f'{len(origins)} returned within one yard of queue positions'


def warsong(walk, a, h, origins):
    players = list(origins)
    totals = {}

    def take():
        pickup(a, players)
        objectives(a, h, 0, 0)
        return 'Horde flag carried, score 0-0'

    def drop():
        h.move(a.point)
        check(h.fields.get(a.guid, {}).get(22), 'carrier not visible in Horde base')
        h.target(a.guid)
        h.send(0x141, pack('<Q', a.guid))
        keepalive = time.monotonic() + 30
        while a.me[22]:
            a.receive()
            if time.monotonic() > keepalive:
                for p in players:
                    p.collect()
                keepalive = time.monotonic() + 30
        h.collect()
        a.collect()
        check(pack('<QQ', h.guid, a.guid) in h.packets(0x143), 'missing attack start')
        check(not a.me[22] and world_states(h).get(1546) == -1 and object_near(h, 179786),
              f'carrier HP={a.me[22]}, flag state={world_states(h).get(1546)}')
        rows = objectives(a, h, 0, 0)
        check(rows[a.guid][1] == rows[h.guid][0] == 1, f'kills/deaths={rows}')
        return 'one killing blow, one death, flag on ground, score 0-0'

    def restore():
        use_flag(h, 179786)
        # A manual return updates the carrier icon. The timed reset clears state 1546.
        check(world_states(h).get(2339) == 1 and h.packets(0x2d2).count(pack('<I', 8192)) == 1
              and not object_near(h, 179786) and object_near(h, 179831), 'flag not home')
        objectives(a, h, 0, 1)
        return 'one Horde return, score 0-0'

    def capture(number):
        pickup(a, players)
        cross_field(a, (1540, 1481, 352), players)
        for p in players:
            p.collect()
            totals[p] = p.count(20558), p.me.get(1254, 0), len(p.events)
        a.send(0xb4, pack('<I', 3646))
        for p in players:
            p.collect()
            states = world_states(p)
            check(states.get(1581) == number and states.get(1582, 0) == 0,
                  f'score updates={states.get(1581)}-{states.get(1582)}')
            marks, honor, start = totals[p]
            result = [op for op, _ in p.events[start:] if op in (0x23f, 0x240)]
            won = p.identity[1] == 3
            check(result == ([0x23f if won else 0x240] if number == 3 else []),
                  f'capture {number}, result packets={result}')
            if number < 3:
                check(p.count(20558) == marks and p.me.get(1254, 0) - honor == (48 if won else 0),
                      f'wrong payout for capture {number}')
        objectives(a, h, number, 1)
        return f'Alliance leads {number}-0, carrier credited {number}, Horde returns=1'

    def awards():
        winner, rows = scoreboard(a)
        check(winner == 1, f'winner={winner}')
        holiday = rows[a.guid][2] == 288
        for p in players:
            p.collect()
            won = p.identity[1] == 3
            # The final capture adds 48, the win adds 24. A holiday adds 72 and another 48 for winners.
            bonus = (72 if won else 0) + (120 if won else 72) * holiday
            marks, honor, _ = totals[p]
            delta = p.count(20558) - marks, p.me.get(1254, 0) - honor
            check(delta == (3 if won else 1, bonus) and rows[p.guid][2] == bonus + (96 if won else 0),
                  f'won={won}, marks and honor change={delta}, scoreboard bonus={rows[p.guid][2]}')
            check(scoreboard(p) == (winner, rows), 'final scoreboard changed')
            p.collect()
            check(delta == (p.count(20558) - marks, p.me.get(1254, 0) - honor), 'repeat payout')
        return f'one result per character, marks 3/1, holiday={holiday}'

    step = walk.step
    step('pickup', 'carry Horde flag at 0-0', take, needs=['warsong_join'], timeout=150)
    step('drop', 'carrier dies, flag drops at 0-0', drop, needs=['pickup'], timeout=360)
    step('return', 'return before automatic reset, 0-0', restore, needs=['drop'])
    step('resurrect', 'revive at spirit guide', lambda: resurrect(a), needs=['drop'], timeout=55)
    for n in range(1, 4):
        step(f'capture_{n}', f'Alliance scores {n}-0', lambda: capture(n),
             needs=['resurrect', 'return'] if n == 1 else [f'capture_{n-1}'], timeout=260)
    step('awards', 'one payout per character, stable on replay', awards, needs=['capture_3'])
    step('exit', 'all return to queue positions', lambda: leave(origins, WARSONG), needs=['capture_3'])


def stables(a):
    a.move((1166, 1200, -56))
    banner = object_near(a, 180087)
    check(banner, 'no neutral stables banner')
    a.approach(banner)
    a.send(0x12e, pack('<IH', 21651, 0x800) + cast(21651, banner)[6:])
    while not world_states(a).get(1769):
        time.sleep(1)
        a.collect()
    while not world_states(a).get(1776):
        time.sleep(1)
        a.collect()
    states = world_states(a)
    check(states.get(1769) == 0 and states.get(1767) == states.get(1779) == 1,
          f'stables={states.get(1767)}, bases={states.get(1779)}')
    return f'contested then occupied, Alliance resources={states[1776]}'


def run(walk):
    if token := os.getenv('WALK_PVP_ROLLOVER'):
        walk.step('rollover', 'yesterday retains exactly one kill and its honor',
                  lambda: rollover(walk.player, token))
        return
    check(len(walk.clients) >= 3, 'PvP requires at least three clients')
    a, b, h = walk.clients[:3]
    duels(walk, a, b)
    open_world(walk, a, h)
    for p in (a, b, h):
        p.close()
    teams = ([a, b, *walk.clients[4::2]], [h, *walk.clients[3::2]])
    existing = {}
    if guids := os.getenv('WALK_PVP_TEAMS'):
        existing = dict(zip(walk.clients, map(int, guids.split(',')), strict=True))
    walk.step('capitals', 'both teams reach the capital cities', lambda: capitals(teams, existing),
              assisted=True, timeout=180)
    for bg, name in [(WARSONG, 'warsong'), (ARATHI, 'arathi')]:
        origins = {}
        setup = 'capitals'
        if bg == ARATHI and 'withdraw' in walk.results:
            setup = 'arathi_capitals'
            walk.step(setup, 'fresh teams without Deserter', lambda: capitals(teams),
                      assisted=True, timeout=180)
        walk.step(name + '_queue', 'every player queues at a battlemaster',
                  lambda: queue(teams, bg, origins), needs=[setup], timeout=100, assisted=bg == ARATHI)
        walk.step(name + '_invite', 'one match invites both teams',
                  lambda: invitations(origins, bg), needs=[name + '_queue'], timeout=50)
        walk.step(name + '_join', 'enter on correct teams at 0-0',
                  lambda: port(teams, bg), needs=[name + '_invite'], timeout=45)
        walk.step(name + '_gates', 'gates closed until match starts',
                  lambda: gates(list(origins)), needs=[name + '_join'], timeout=150)
        if bg == WARSONG:
            warsong(walk, a, h, origins)
            if walk.results['warsong_invite'] == 'pass' and walk.results['exit'] != 'pass':
                walk.step('withdraw', 'leave the unfinished instance at the queue locations',
                          lambda: leave(origins, WARSONG), needs=['warsong_join'], timeout=45)
        else:
            walk.step('stables', 'claim the stables and gain resources', lambda: stables(a),
                      needs=['arathi_gates'], timeout=170)
        if walk.results[name + '_invite'] == 'fail':
            for p in origins:
                p.send(0x2d5, pack('<IB', bg, 0))
                p.collect()
