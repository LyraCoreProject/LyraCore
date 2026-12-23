"""Five Deadmines clients, then two independent Zul'Gurub groups.

Use five dedicated accounts with temporary GM access. Revoke after stage.
Grant again for raid_setup, revoke after raid_stage, grant after b_enter,
revoke after b_exit, grant after conflict and revoke after raid_leave.
The walk waits for each change. WALK_RAID_ONLY=1 skips the dungeon.
"""

import math
import os
from struct import pack, unpack_from
import time

from headless import cast, packed_guid, spell_go_parts, spell_id
from walk_client import check
from walk_wire import u32

MINES = (-11208.5, 1685.34, 25.76)
EXIT = (-14.36, -393.38, 64.56)
FACTORY = (-191.67, -453.18, 54.57)
GURUB = (-11915.8, -1236.43, 96.15)
RAID_EXIT = (-11917, -1221, 97.56)
VENOXIS = (-12029, -1733, 43)
JEKLIK = (-12288, -1380, 145)
FLAMESTRIKE = 11829
KICK_COOLDOWN_SECONDS = 10
KICK_LOCKOUT_SECONDS = 5
KICK_ATTEMPTS = 4


def stamp():
    return int(time.monotonic() * 1000) & 0xffffffff


def relocate(p, place):
    start = len(p.events)
    p.chat('.tele ' + place)
    replies = [b for op, b in p.events[start:] if op == 0xc7 and packed_guid(b) == p.guid]
    check(replies, f'no teleport to {place}')
    body = replies[-1]
    p.point = unpack_from('<fff', body, 1 + body[0].bit_count() + 12)


def speed(p, rate):
    start = len(p.events)
    p.chat(f'.speed {rate}')
    for op, body in p.events[start:]:
        if op == 0xe2 and packed_guid(body) == p.guid:
            order = u32(body, 1 + body[0].bit_count())
            p.send(0xe3, pack('<QIIIffffI', p.guid, order, 0, stamp(), *p.point, 0, 0) + body[-4:])
            p.collect()
            return
    raise ValueError(f'no speed order for rate {rate}')


def travel(players, point, pace=6.5):
    starts = [p.point for p in players]
    duration = max(math.dist(start, point) for start in starts) / pace
    steps = max(1, math.ceil(duration / 0.3))
    for i in range(steps + 1):
        if i:
            time.sleep(duration / steps)
        for p, start in zip(players, starts):
            angle = math.atan2(point[1] - start[1], point[0] - start[0])
            p.point = tuple(a + (b - a) * i / steps for a, b in zip(start, point))
            p.send(0xb5 if not i else 0xb7 if i == steps else 0xee,
                   pack('<IIffffI', int(i < steps), stamp(), *p.point, angle, 0))
    for p in players:
        p.collect()


def roll(players, jobs):
    check(len(players) == len(jobs), f'{len(jobs)} clients required')
    for p, job in zip(players, jobs):
        p.logon()
        # A busy shared Realm can pause longer than the default ten-second ping timeout.
        p.world.socket.settimeout(90)
        p.create(job=job)
        p.enter()
        permissions([p], True)
        p.chat('.level 60')
        check(p.me[34] == 60, f'level={p.me[34]}')
        gear = {
            4: (22802, *range(22476, 22484), 23045, 23053, 23038, 19406),
            1: (23054, 21680, 21672, 19146, 19389, 21493, 23045, 23053, 23038, 19406),
            8: (22589, *range(22496, 22504), 23050, 19379),
        }
        for entry in gear[job]:
            p.chat(f'.additem {entry}')
            slot = next((s for s, g in p.bags().items() if p.fields[g][3] == entry), None)
            check(slot, f'gear {entry} missing')
            p.equip(slot)
    return f'{len(players)} level 60 characters with armor and weapons'


def kick_training(p):
    p.chat('.money 10000')
    relocate(p, 'goldshire')
    speed(p, 10)
    travel([p], (-9465, 13, 64), 60)
    speed(p, 1)
    trainer = p.nearest(917)
    check(trainer, 'Keryn absent')
    p.approach(trainer)
    p.request(0x1b0, pack('<Q', trainer), 0x1b1)
    p.send(0x1b2, pack('<QI', trainer, 1771))
    p.collect()
    learned = [u32(b) for b in p.packets(0x12b)]
    check(1766 in learned, f'learned={learned}')
    return 'trained Kick rank 1'


def stance_training(p):
    relocate(p, 'stormwind')
    speed(p, 10)
    travel([p], (-8612, 383, 103), 60)
    speed(p, 1)
    harry, bart = p.nearest(6089), p.nearest(6090)
    check(harry and bart, 'Harry or Bartleby absent')
    p.approach(harry)
    p.accept(harry, 1639)
    p.approach(bart)
    p.turn_in(bart, 1639)
    p.accept(bart, 1640)
    p.target(bart)
    p.send(0x141, pack('<Q', bart))
    p.wait(0x198, pack('<I', 1640))
    p.send(0x142)
    p.turn_in(bart, 1640)
    p.move((-8605, 389, 103))
    for delay in (1, 5, 10, 20, 30):
        time.sleep(delay)
        p.send(0x189, pack('<QI', bart, 1665))
        p.collect()
        if p.quest_slot(1665) is not None:
            break
    check(p.quest_slot(1665) is not None, 'no Bartleby’s Mug after surrender')
    p.approach(harry)
    p.turn_in(harry, 1665)
    learned = [u32(b) for b in p.packets(0x12b)]
    check(71 in learned and 355 in learned, f'learned={learned}')
    return 'Bartleby surrendered, learned Defensive Stance and Taunt'


def stage(players, point):
    for p in players:
        relocate(p, 'westfallcoast')
        speed(p, 10)
    travel(players, point, 60)
    for p in players:
        speed(p, 1)
        p.chat('.heal')
    return f'{len(players)} at {point}, normal speed'


def permissions(players, enabled=False):
    pending = list(players)
    while pending:
        for p in pending.copy():
            denied = any(b'permission denied' in b for b in p.chat('.gps'))
            if denied != enabled:
                pending.remove(p)
        if pending:
            time.sleep(2)
    return 'temporary GM access enabled' if enabled else 'GM commands refused for all clients'


def form(party):
    for member in party[1:]:
        invite(party[0], member)
    return f'group size={len(party)}'


def invite(leader, member):
    leader.send(0x6e, member.name.encode() + b'\0')
    leader.collect()
    member.wait(0x6f, leader.name.encode() + b'\0')
    member.send(0x72)
    member.collect()
    leader.collect()
    for p, other in ((leader, member), (member, leader)):
        check(any(other.name.encode() + b'\0' + pack('<Q', other.guid) in b for b in p.packets(0x7d)),
              'missing peer in group list')
    return 'both group lists include peer'


def portal(p, trigger, destination):
    p.send(0xb4, pack('<I', trigger))
    return transfer(p, destination)


def transfer(p, destination):
    packets = p.world.collect()
    for op, body in packets:
        if op == 0x3e:
            # World ports replace the visible set without individual destroys.
            for guid in list(p.points):
                p.forget(guid)
        p.observe(op, body)
    maps = [u32(b) for op, b in packets if op == 0x3e]
    aborts = [body[0] for op, body in packets if op == 0x40]
    check(3 not in aborts, 'SMSG_TRANSFER_ABORTED 3, five instances this hour')
    check(maps == [destination], f'maps={maps} aborts={aborts}')
    body = next(b for op, b in packets if op == 0x3e)
    check(p.types.get(p.guid) == 4, 'missing self create after world port')
    p.map, *xyz = unpack_from('<Ifff', body)
    p.point = tuple(xyz)
    p.send(0x26a, pack('<Q', p.guid))
    return f'world port to map {p.map}'


def shared(players, outsider=None):
    for p in players:
        p.collect()
        for other in players:
            if other != p:
                check(other.guid in p.points, 'group member not visible')
        if outsider:
            check(outsider.guid not in p.points, 'outsider visible in group')
    if outsider:
        outsider.collect()
        check(not any(p.guid in outsider.points for p in players), 'group visible to outsider')
    return 'group mutually visible, outsider isolated' if outsider else 'group mutually visible'


def quest(p):
    relocate(p, 'stormwind')
    speed(p, 10)
    travel([p], (-8391, 635, 95), 60)
    speed(p, 1)
    npc = p.nearest(6579)
    check(npc, 'Shoni absent')
    p.approach(npc)
    p.gossip(npc)
    return p.accept(npc, 2040)


def objects(p, entry):
    return [g for g, kind in p.types.items() if kind == 5 and p.fields[g][3] == entry]


def pool_choices(p):
    # Instance pool copies carry both the pool tag and the copy bit. Some
    # rolls put all the copper deeper in the mine, outside the entrance view.
    return {g for g, kind in p.types.items() if kind == 5 and (g >> 46) & 3 == 3}


def pool(party, solo):
    a, *others, c = [pool_choices(p) for p in (*party, solo)]
    party[0].nodes = a
    check(all(a == b for b in others) and a.isdisjoint(c), f'pool choices={a}, {others}, {c}')
    return f'entrance pool copies: {len(a)} shared, {len(c)} solo'


def cast_hit(p, spell, target=0, *, allow_melee_miss=False):
    refusals = []
    attempts = 3 if spell == 355 else 2
    positional = {pack('<IBB', spell, 2, 0x7c)}
    if spell == 355:
        positional.add(pack('<IBB', spell, 2, 0x59))
    for attempt in range(attempts):
        if target:
            face(p, target)
            aim = p.point, p.points[target]
        p.send(0x12e, cast(spell, target))
        packets = p.collect()
        errors = [body for op, body in packets if op == 0x130 and len(body) > 5 and u32(body) == spell]
        if not target or len(errors) != 1 or errors[0] not in positional:
            break
        refusals.append((errors[0].hex(), aim, p.points.get(target)))
        if attempt + 1 == attempts:
            break
        if spell == 355:
            p.collect()
            p.approach(target)
    results = [b.hex() for op, b in packets if op == 0x130 and u32(b) == spell]
    go = next((b for op, b in packets if op == 0x132 and spell_id(b) == spell
               and packed_guid(b) == p.guid), None)
    check(go, f'no spell go for {spell}, results={results}, refusals (result, aim, latest)={refusals}')
    if target:
        hits, misses, _ = spell_go_parts(go)
        # SPELL_MISS_MISS, SPELL_MISS_DODGE, SPELL_MISS_PARRY.
        if allow_melee_miss and target not in hits and any(
                guid == target and reason in (1, 3, 4) for guid, reason in misses):
            return None
        check(target in hits, f'spell={spell}, hits={hits}, misses={misses}')
    return f'SMSG_SPELL_GO {spell}'


def start(p, g):
    p.target(g)
    p.send(0x141, pack('<Q', g))


def attackers(p):
    return {unpack_from('<Q', b)[0] for b in p.packets(0x143) if b[8:] == pack('<Q', p.guid)}


def pull(party):
    p, tank = party[:2]
    p.send(0x7a, pack('<IQI', 0, 0, 2))
    p.collect()
    target = p.nearest(1729)
    check(target, 'no living Evoker')
    p.evoker = tank.evoker = target
    for _ in range(5):
        travel(party, p.points[target])
        p.approach(target)
        start(p, target)
        time.sleep(1)
        p.collect()
        if target in attackers(p):
            break
    p.send(0x142)
    p.collect()
    tank.collect()
    check(target in attackers(p), f'Evoker={target} attackers={attackers(p)}')
    return f'Evoker targets rogue, attackers={len(attackers(p))}'


def pack_attack(players):
    p = players[0]
    p.collect()

    def engaged():
        return [g for g, kind in p.types.items() if kind == 3 and p.fields[g].get(46, 0) & 0x80000
                and math.dist(p.point, p.points[g]) < 40]

    if len(engaged()) < 2:
        miner = p.nearest(598)
        check(miner, 'no Miner to pull beside Evoker')
        # The miner may aggro during approach, before an explicit swing.
        # Watch its combat flag through both actions instead of waiting for
        # an attack-start packet the movement fence may already have read.
        p.approach(miner)
        start(p, miner)
        while len(engaged()) < 2:
            face(p, miner)
            p.collect()
            time.sleep(.25)
        p.send(0x142)
        p.collect()
    active = engaged()
    check(p.evoker in active and len(active) > 1, f'engaged entries={[p.fields[g][3] for g in active]}')
    return f'{len(active)} engaged'


def taunt(tank):
    g = tank.evoker
    tank.collect()
    tank.approach(g)
    before = len(tank.events)
    cast_hit(tank, 355, g)
    if (0x143, pack('<QQ', g, tank.guid)) not in tank.events[before:]:
        tank.wait(0x143, pack('<QQ', g, tank.guid))
    return 'Taunt followed by Evoker attack on warrior'


def evoker_flamestrike(guid, op, body):
    return op in (0x131, 0x132) and packed_guid(body) == guid and spell_id(body) == FLAMESTRIKE


def interrupt(p):
    g = p.evoker
    missed = 0
    repulled = False
    cancel = (0x2a6, pack('<QI', g, FLAMESTRIKE))
    try:
        for _ in range(KICK_ATTEMPTS):
            phase = 'approach'
            p.approach(g)
            phase = 'first Flamestrike'
            # Quick Flame Ward is Physical. Flamestrike is the Evoker's Fire spell.
            while True:
                op, body = p.receive()
                if op == 0x131 and evoker_flamestrike(g, op, body):
                    break
                if not repulled and not p.fields.get(g, {}).get(46, 0) & 0x80000:
                    check(p.fields.get(g, {}).get(22), 'Evoker dead or out of sight before Kick')
                    phase = 're-engage'
                    p.approach(g)
                    start(p, g)
                    p.wait(0x143, pack('<QQ', g, p.guid))
                    p.send(0x142)
                    repulled = True
                    phase = 'Flamestrike after re-engaging'
            phase = 'Kick response'
            begin = len(p.events)
            sent_at = time.monotonic()
            if cast_hit(p, 1766, g, allow_melee_miss=True):
                break
            missed += 1
            if missed < KICK_ATTEMPTS:
                phase = 'Kick cooldown'
                time.sleep(KICK_COOLDOWN_SECONDS)
        else:
            raise ValueError(f'Kick never landed after {missed} misses')

        after = p.events[begin:]
        check(cancel in after,
              f'Kick landed after {missed} misses but Flamestrike was not cancelled')
        check(not any(evoker_flamestrike(g, op, body) for op, body in after),
              'Evoker started or completed Flamestrike during the Kick exchange')

        phase = 'next Flamestrike'
        # Time from before the Kick request bounds the duration observable on the client.
        while True:
            op, body = p.receive()
            if evoker_flamestrike(g, op, body):
                check(op == 0x131, 'interrupted Flamestrike completed without a fresh cast start')
                elapsed = time.monotonic() - sent_at
                check(elapsed >= KICK_LOCKOUT_SECONDS,
                      f'Evoker restarted Flamestrike during Kick lockout ({elapsed:.2f}s)')
                return (f'Kick cancelled Flamestrike after {missed} missed Kicks, '
                        f'next Flamestrike observed {elapsed:.2f}s after the Kick request')
    except TimeoutError as error:
        casts = sorted({(packed_guid(body), spell_id(body), hex(op))
                        for op, body in p.events if op in (0x131, 0x132)})
        evoker = p.fields.get(g, {})
        raise TimeoutError(f'{phase}, {missed} Kick misses, Evoker={g}, health={evoker.get(22)}, '
                           f'in combat={bool(evoker.get(46, 0) & 0x80000)}, repulled={repulled}, '
                           f'cancelled={cancel in p.events}, casts (caster, spell, opcode)={casts}, '
                           f'{error}') from error


def face(p, g):
    x, y, _ = p.points[g]
    angle = math.atan2(y - p.point[1], x - p.point[0]) % math.tau
    p.send(0xda, pack('<IIffffI', 0, stamp(), *p.point, angle, 0))


def fight(players, g):
    travel(players, players[0].points[g])
    for p in players:
        check(p.me[22], 'dead before pull')
        if math.dist(p.point, p.points[g]) > 4:
            p.approach(g)
        face(p, g)
        start(p, g)
    leader = players[0]
    blast = 0
    while leader.fields[g].get(22):
        if time.monotonic() >= blast:
            for mage in players:
                if mage.identity[2] == 8:
                    mage.send(0x12e, cast(10202))
            blast = time.monotonic() + 1.6
        for p in players:
            packets = p.collect()
            if any(op == 0x146 for op, _ in packets):
                face(p, g)
            check(p.me[22], f'player died fighting entry {leader.fields[g][3]}')
            if p.fields.get(g, {}).get(22) and math.dist(p.point, p.points[g]) > 4:
                p.approach(g)
        time.sleep(.4)
    return f'entry={leader.fields[g][3]} health=0'


def clear(players, evoker=None):
    p = players[0]
    count = 0
    while True:
        for member in players:
            member.collect()
        choices = [g for g, kind in p.types.items() if kind == 3 and p.fields[g].get(22)
                   and (g == evoker or p.fields[g].get(46, 0) & 0x80000)
                   and math.dist(p.point, p.points[g]) < 40]
        if not choices:
            if evoker:
                check(evoker in p.fields and not p.fields[evoker].get(22), 'Evoker still alive or out of sight')
            return f'killed {count}'
        fight(players, min(choices, key=lambda g: math.dist(p.point, p.points[g])))
        count += 1


def door(p, state):
    p.collect()
    states = [p.fields[g].get(14, 0) for g in objects(p, 13965)]
    check(states == [state], f'Factory Door states={states}')
    return f'Factory Door state={state}'


def factory(players):
    travel(players, FACTORY)
    p = players[0]
    check(all(q.me[22] for q in players), 'casualties en route')
    check(p.nearest(644), 'Rhahk absent')
    p.factory_nodes = pool_choices(p)
    check(all(pool_choices(q) == p.factory_nodes for q in players), 'factory pool choices differ')
    p.factory_door = objects(p, 13965)
    return door(p, 1)


def boss(players, entry):
    p = players[0]
    p.corpse = p.nearest(entry)
    check(p.corpse, f'no living {entry}')
    result = fight(players, p.corpse)
    check(any(pack('<QQ', q.guid, p.corpse) in p.packets(0x143) for q in players),
          'no party attack on boss')
    return result


def loot_boss(p):
    p.approach(p.corpse)
    _, items = p.open_loot(p.corpse)
    check(items, 'no items on boss')
    take_items(p, items)
    p.release(p.corpse)
    return f'items={items}'


def chest(players):
    p = players[0]
    for point in ((-293, -501, 50), (-210, -600, 20), (-100, -786, 18)):
        if objects(p, 75293):
            break
        travel(players, point)
    choices = objects(p, 75293)
    check(choices, 'no Large Battered Chest in any of the three rooms')
    g = min(choices, key=lambda g: math.dist(p.point, p.points[g]))
    p.chest_point = p.points[g]
    p.chest_guid = g
    travel(players, p.chest_point)
    clear(players)
    p.move(p.chest_point)
    # Opening uses a GameObject mask with the same packed GUID as a unit cast.
    p.send(0x12e, pack('<IH', 3365, 0x800) + cast(3365, g)[6:])
    body = p.wait(0x160, pack('<Q', g))
    check(body[8], f'chest error={body[9]}')
    money = u32(body, 9)
    if money:
        p.request(0x15e, b'', 0x165)
    items = [unpack_from('<BII', body, 14 + i*22) for i in range(body[13])]
    check(money or items, 'empty on first open')
    take_items(p, items)
    p.release(g)
    while g in p.fields:
        p.receive()
    return f'looted {len(items)} stacks, {money} copper, chest removed'


def take_items(p, items):
    for slot, entry, count in items:
        before = p.count(entry)
        p.send(0x108, bytes([slot]))
        p.collect()
        check(p.count(entry) == before + count, f'item {entry} missing')


def cross(players, point, trigger, destination):
    check(all(p.me[22] for p in players), 'dead before travel')
    travel(players, point)
    for member, p in enumerate(players, 1):
        check(p.me[22], f'member {member} died on the way to trigger {trigger}')
    for p in players:
        portal(p, trigger, destination)
    shared(players)
    return f'{len(players)} reached map {destination}'


def leave_mines(players):
    # Revisiting the looted chest can pull a fresh pack on the way back.
    clear(players)
    return cross(players, EXIT, 119, 0)


def revisit(players):
    p = players[0]
    # A pooled chest is itself a choice. Only that GUID should disappear.
    removed = {getattr(p, 'chest_guid', None)}
    check(pool_choices(p) == p.nodes - removed, 'entrance pool changed')
    travel(players, FACTORY)
    check(p.nodes or p.factory_nodes, 'no pool choices to verify in either room')
    changes = pool_choices(p) ^ (p.factory_nodes - removed)
    check(not changes, f'factory pool changed: {changes}')
    check(not p.nearest(644), 'Rhahk alive again')
    return 'Rhahk still dead, ' + door(p, 0)


def depleted(players):
    p = players[0]
    travel(players, p.chest_point)
    check(objects(p, 13965) or p.nearest() or objects(p, 75293), 'empty view at chest')
    check(not any(math.dist(p.points[g], p.chest_point) < 1 for g in objects(p, 75293)),
          'chest refilled')
    return 'looted chest still absent'


def reset(p):
    p.send(0x31d)
    p.collect()
    check(pack('<I', 36) in p.packets(0x31e), f'reset failed={p.packets(0x31f)}')
    return 'SMSG_INSTANCE_RESET map 36'


def wipe(players):
    p = players[0]
    g = p.nearest(644)
    check(g, 'Rhahk absent')
    p.home = p.points[g]
    check(p.fields[g][22] == p.fields[g][28], 'boss injured before pull')
    for member in players:
        member.approach(g)
        start(member, g)
    while p.fields[g][22] == p.fields[g][28]:
        p.receive()
    for member in players:
        member.send(0x142)
    while any(member.me[22] for member in players):
        for member in players:
            member.collect()
        check(p.fields[g][22], 'boss died too')
        time.sleep(1)
    return 'all dead, boss survived'


def release(players):
    for p in players:
        p.send(0x15a)
        transfer(p, 0)
        check(p.me.get(190, 0) & 16, 'missing ghost flag')
    return 'ghosts in Westfall'


def run_back(players):
    cross(players, MINES, 78, 36)
    for p in players:
        check(p.me[22] > 1 and not p.me.get(190, 0) & 16, 'still a ghost')
    p = players[0]
    travel(players, (-161, -428, 56))
    g = p.nearest(644)
    check(g, 'boss still absent')
    hp = p.fields[g][22]
    distance = math.dist(p.points[g], p.home)
    # Rhahk patrols, so the pull point is only somewhere on his route.
    check(hp == p.fields[g][28] and distance < 20,
          f'health={hp}, distance from pull point={distance:.1f}')
    return f'party revived, boss full health on his patrol ({distance:.1f} yd from the pull point)'


def magic(mages):
    for p in mages:
        p.chat('.money 2000000')
        relocate(p, 'goldshire')
        speed(p, 10)
    travel(mages, (-9471, 34, 64), 60)
    for p in mages:
        speed(p, 1)
        trainer = p.nearest(328)
        check(trainer, 'Zaldimar absent')
        p.approach(trainer)
        p.request(0x1b0, pack('<Q', trainer), 0x1b1)
        training = [1467, 8440, 8441, 8442, 10203, 10204]
        for spell in training:
            pair = pack('<QI', trainer, spell)
            p.send(0x1b2, pair)
            check((0x1b3, pair) in p.collect(), f'failed to train {spell}')
        check(pack('<I', 10202) in p.packets(0x12b), 'missing rank 6')
    return 'Arcane Explosion rank 6'


def occupied(p):
    p.send(0x31d)
    p.collect()
    check(any(b.endswith(pack('<I', 36)) for b in p.packets(0x31f)) and not p.packets(0x31e),
          'no occupied reset failure')
    return 'SMSG_INSTANCE_RESET_FAILED for map 36'


def fresh(players):
    p = players[0]
    old = getattr(p, 'factory_door', None)
    cross(players, MINES, 78, 36)
    factory(players)
    check(old and old != p.factory_door, 'missing or same door GUID after reset')
    return 'new door GUID, door shut and boss alive'


def raid_info(p):
    body = p.request(0x2cd, b'', 0x2cc)
    rows = [unpack_from('<III', body, 4 + 12*i) for i in range(u32(body))]
    return [(run, seconds) for world, seconds, run in rows if world == 309]


def convert(players):
    form(players)
    leader = players[0]
    leader.send(0x28e)
    for p in players:
        p.collect()
        check(p.packets(0x7d)[-1][0] == 1, 'party not converted')
        check(not raid_info(p), 'already saved to Zul’Gurub')
    return f'{len(players)} raid members, no saves'


def raid_port(players):
    cross(players, GURUB, 3928, 309)
    for p in players:
        times = [u32(b, 8) for b in p.packets(0x2fa) if u32(b, 4) == 309]
        check(len(times) == 1 and 0 < times[0] <= 3 * 86400, f'raid timers={times}')
        p.reset_due = time.monotonic() + times[0]
    return f'{len(players)} entered Zul’Gurub, reset in {times[0]}s'


def saved_id(players, expected=None):
    rows = [raid_info(p) for p in players]
    check(all(len(row) == 1 for row in rows), f'raid info={rows}')
    run = rows[0][0][0]
    check(run and (expected is None or run == expected), f'expected ID={expected}, got {rows}')
    for p, [(number, seconds)] in zip(players, rows):
        check(number == run and seconds > 0 and abs(time.monotonic() + seconds - p.reset_due) < 10,
              f'inconsistent ID or reset timer, raid info={rows}')
    return run, seconds


def protection(players, on):
    for p in players:
        p.chat('.god on' if on else '.god off')
        check(bool(p.me.get(190, 0) & 8) == on, f'god mode did not change to {on}')
        speed(p, 10 if on else 1)


def assisted_kill(p, target):
    # .kill credits the caller through combat::kill_creature and raid_lockout::creature_died.
    check(target and p.fields[target].get(22), 'missing living target')
    p.target(target)
    p.chat('.kill')
    check(p.fields[target].get(22) == 0, f'entry {p.fields[target][3]} survived')


def raid_kill(group):
    leader = group[0]
    protection(group, True)
    leader.trash = leader.nearest(11371)
    assisted_kill(leader, leader.trash)
    leader.survivor = leader.nearest(11371)
    check(leader.survivor and not any(raid_info(p) for p in group), 'missing pack or saved on trash')
    travel(group, JEKLIK, 55)
    leader.jeklik = leader.nearest(14517)
    check(leader.jeklik, 'Jeklik absent before save')
    travel(group, VENOXIS, 55)
    assisted_kill(leader, leader.nearest(14507))
    for p in group:
        p.collect()
        check(p.packets(0x2cb) == [bytes(4)], 'missing or duplicate save-created notice')
    return 'one trash mob and Venoxis dead, save notice for each player'


def inspect_save(group, expected=None):
    run, seconds = saved_id(group, expected)
    group[0].save = run
    return f'{len(group)} members saved to {run}, reset in {seconds}s'


def raid_exit(group):
    travel(group, RAID_EXIT, 55)
    protection(group, False)
    return cross(group, RAID_EXIT, 3930, 0)


def raid_reset(group):
    leader = group[0]
    leader.send(0x31d)
    leader.collect()
    check(pack('<I', 309) not in leader.packets(0x31e), 'reset succeeded for Zul’Gurub')
    run, seconds = saved_id(group, leader.save)
    return f'outside reset left ID {run} intact, {seconds}s'


def raid_return(group):
    raid_port(group)
    leader = group[0]
    run, seconds = saved_id(group, leader.save)
    for p in group:
        check(p.fields.get(leader.survivor, {}).get(22), 'surviving trash missing')
        check(not p.fields.get(leader.trash, {}).get(22), 'dead trash alive again')
    return f'ID {run}, {seconds}s, same live and dead trash'


def newcomer(group, recruit):
    check(not raid_info(recruit), 'recruit already saved')
    invite(group[0], recruit)
    raid_port([recruit])
    shared(group + [recruit])
    # DungeonMap::BindPlayerOrGroupOnEnter copies the permanent group bind on entry.
    run, _ = saved_id([recruit], group[0].save)
    check(recruit.packets(0x2cb) == [bytes(4)], 'no save notice on joining saved group')
    return f'unsaved recruit joined ID {run} and saved on entry'


def leave_group(p):
    p.send(0x7b)
    p.collect()


def conflict(first, second, recruit):
    home, other = first[0].save, second[0].save
    check(home != other, f'both raids saved to {home}')
    visitor = first[1]
    cross([visitor], RAID_EXIT, 3930, 0)
    leave_group(visitor)
    invite(second[0], visitor)
    # MapManager::CreateInstance routes a permanent personal bind ahead of the group's.
    raid_port([visitor])
    shared([first[0], recruit, visitor])
    shared(second, visitor)
    saved_id([visitor], home)
    return f'joined group {other} but ported back to {home}, only original raid visible'


def restore(group):
    leader = group[0]
    protection(group, True)
    travel(group, VENOXIS, 55)
    for p in group:
        check(p.nearest() and not p.nearest(14507), 'empty view or Venoxis alive')
    travel(group, JEKLIK, 55)
    for p in group:
        check(p.nearest(14517) == leader.jeklik, 'Jeklik missing or replaced')
    return 'Venoxis remains dead, same living Jeklik'


def next_boss(group):
    assisted_kill(group[0], group[0].jeklik)
    return 'Jeklik dead'


def raid(walk, players):
    step = walk.step
    first, second, recruit = players[:2], players[2:4], players[4]
    step('raid_setup', 'five fresh level 60s', lambda: roll(players, [8] * 5),
         assisted=True, timeout=200)
    step('raid_stage', 'at Zul’Gurub', lambda: stage(players, GURUB), needs=['raid_setup'],
         assisted=True, timeout=240)
    step('raid_ordinary', 'GM access revoked', lambda: permissions(players), needs=['raid_stage'],
         assisted=True, timeout=120)
    groups = [('a', first), ('b', second)]
    for key, group in groups:
        step(key + '_form', 'unsaved raid', lambda: convert(group), needs=['raid_ordinary'])
        step(key + '_enter', 'raid and timer', lambda: raid_port(group), needs=[key + '_form'], timeout=100)
    step('kill_access', 'grant GM for boss kills', lambda: permissions(players[:4], True), assisted=True,
         needs=['raid_ordinary'], timeout=120)
    for key, group in groups:
        step(key + '_kill', 'kill Venoxis, notify both', lambda: raid_kill(group),
             needs=[key + '_enter', 'kill_access'], assisted=True, timeout=120)
        step(key + '_info', 'shared ID and reset timer', lambda: inspect_save(group), needs=[key + '_kill'])
        step(key + '_exit', 'leave the raid map', lambda: raid_exit(group),
             needs=[key + '_kill'], assisted=True, timeout=90)
    step('revoke', 'GM access revoked for returns', lambda: permissions(players), needs=['kill_access'],
         assisted=True, timeout=120)
    step('raid_reset', 'reset all cannot clear saved raid', lambda: raid_reset(first),
         needs=['a_exit', 'a_info', 'revoke'])
    for key, group in groups:
        step(key + '_return', 'return to same ID and pack', lambda: raid_return(group),
             needs=[key + '_exit', key + '_info', 'revoke'], timeout=100)
    step('recruit', 'new member enters saved A', lambda: newcomer(first, recruit), needs=['a_return'], timeout=100)
    step('conflict', 'A member cannot enter B', lambda: conflict(first, second, recruit),
         needs=['recruit', 'b_return'], timeout=100)
    joined = [first[0], recruit]
    step('restore_access', 'grant GM for travel and second kill', lambda: permissions(joined, True),
         needs=['recruit'], assisted=True, timeout=120)
    step('restore', 'Venoxis dead and Jeklik alive', lambda: restore(joined),
         needs=['restore_access'], assisted=True, timeout=90)
    step('jeklik', 'kill second boss', lambda: next_boss(joined), needs=['restore'], assisted=True)
    step('next_save', 'new member shares A after kill', lambda: inspect_save(joined, first[0].save),
         needs=['jeklik'])
    step('raid_leave', 'leave after second kill', lambda: raid_exit(joined), needs=['restore'], assisted=True,
         timeout=90)
    step('raid_done', 'revoke all temporary grants', lambda: permissions(players), needs=['raid_ordinary'],
         assisted=True, timeout=120)


def run(walk):
    step = walk.step
    players = walk.clients[:5]
    if os.getenv('WALK_RAID_ONLY') == '1' and len(players) == 5:
        raid(walk, players)
        return
    step('setup', 'five geared characters', lambda: roll(players, [4, 1, 8, 8, 4]), assisted=True, timeout=200)
    if len(players) < 5:
        return
    rogue, tank, solo = players[0], players[1], players[-1]
    party = players[:-1]
    step('kick_training', 'learn Kick', lambda: kick_training(rogue), needs=['setup'], assisted=True, timeout=100)
    step('mages', 'train Arcane Explosion', lambda: magic(party[2:]), needs=['setup'], assisted=True, timeout=100)
    step('stance_training', 'earn Taunt', lambda: stance_training(tank), needs=['setup'],
         assisted=True, timeout=240)
    step('quest', 'accept Underground Assault', lambda: quest(rogue), needs=['setup'], assisted=True, timeout=90)
    step('stage', 'at Westfall portal', lambda: stage(players, MINES), needs=['setup'],
         assisted=True, timeout=100)
    step('ordinary', 'GM access revoked', lambda: permissions(players), needs=['stage'], assisted=True, timeout=90)
    step('stance', 'Defensive Stance', lambda: cast_hit(tank, 71), needs=['stance_training', 'ordinary'])
    step('party', 'form party', lambda: form(party), needs=['ordinary'])
    for name, p in zip(('leader', 'member', 'third', 'fourth', 'solo'), players):
        step(name, 'enter map 36', lambda: portal(p, 78, 36), needs=['party'])
    step('copies', 'party shares copy, solo separate', lambda: shared(party, solo),
         needs=['leader', 'member', 'third', 'fourth', 'solo'])
    step('pool', 'party shares pool choices, solo separate', lambda: pool(party, solo), needs=['copies'])
    step('pull', 'Evoker attacks rogue', lambda: pull(party), needs=['copies'], timeout=90)
    step('pack', 'fight multiple Defias', lambda: pack_attack(party), needs=['pull'], timeout=60)
    step('taunt', 'warrior takes the target', lambda: taunt(tank), needs=['pull', 'stance'])
    step('interrupt', 'Kick cancels Flamestrike and locks Fire for 5 seconds', lambda: interrupt(rogue),
         needs=['pull', 'kick_training'], timeout=120)
    step('clear', 'kill Evoker and nearby attackers', lambda: clear(party, rogue.evoker),
         needs=['pull'], timeout=150)
    step('occupied', 'reset refused inside', lambda: occupied(rogue), needs=['copies'])
    step('factory', 'Rhahk alive, door shut', lambda: factory(party), needs=['copies'], timeout=100)
    step('boss', 'Rhahk dies in combat', lambda: boss(party, 644), needs=['factory'], timeout=150)
    step('door', 'factory opens', lambda: door(rogue, 0), needs=['boss'])
    step('loot', 'loot reaches bags', lambda: loot_boss(rogue), needs=['boss'])
    step('chest', 'empty a Large Battered Chest', lambda: chest(party), needs=['boss'], timeout=220)
    step('exit', 'party returns to Westfall', lambda: leave_mines(party), needs=['copies'], timeout=150)
    step('return', 'party returns to Deadmines', lambda: cross(party, MINES, 78, 36), needs=['exit'], timeout=90)
    step('saved', 'same pool, boss dead and door open', lambda: revisit(party),
         needs=['return', 'boss'], timeout=100)
    step('depleted', 'chest still gone', lambda: depleted(party), needs=['return', 'chest'], timeout=130)
    step('leave', 'everyone outside', lambda: leave_mines(party), needs=['return'], timeout=150)
    step('reset', 'leader resets instance', lambda: reset(rogue), needs=['leave'])
    step('fresh', 'new copy, closed door and living boss', lambda: fresh(party), needs=['reset'], timeout=90)
    step('wipe', 'entire party dies fighting Rhahk', lambda: wipe(party), needs=['fresh'], timeout=1200)
    step('release', 'ghosts at graveyard', lambda: release(party), needs=['wipe'], timeout=90)
    step('run_back', 'resurrect at portal, boss reset at home', lambda: run_back(party),
         needs=['release'], timeout=270)
    step('retry', 'kill reset boss', lambda: boss(party, 644), needs=['run_back'], timeout=180)
    raid(walk, players)
