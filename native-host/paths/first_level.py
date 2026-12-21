"""A Threat Within, then Kobold Camp Cleanup."""

from collections import Counter
import math
from struct import pack, unpack_from

from walk_client import check
from walk_wire import opcode, u32

WILLEM, MCBRIDE, VERMIN = 823, 197, 6
INTRO, CAMP = 783, 7
ABBEY = (-8912, -143, 81.9)
CAMP_ROAD = [(-8870, -117, 81), (-8830, -133, 81), (-8795, -147, 82)]


def vermin(p):
    fires = [p.points[g] for g, kind in p.types.items()
             if kind == 5 and p.fields[g].get(3) in (2061, 21007, 21008)]
    candidates = [g for g, kind in p.types.items()
                  if kind == 3 and p.fields[g].get(3) == VERMIN and p.fields[g].get(22)
                  and all(math.dist(p.points[g], fire) > 14 for fire in fires)]
    return min(candidates, key=lambda g: (p.fields[g][34], math.dist(p.point, p.points[g])), default=None)


def find(p, entry):
    p.collect()
    guid = vermin(p) if entry == VERMIN else p.nearest(entry)
    check(guid, f'no living entry {entry} near {tuple(round(x) for x in p.point)}')
    p.approach(guid)
    return guid


def travel(p):
    for point in CAMP_ROAD:
        if vermin(p):
            break
        p.move(point)
    guid = find(p, VERMIN)
    return f'visible entry={VERMIN} health={p.fields[guid][22]}'


def progress(p):
    return p.me[34], p.me.get(716, 0), p.me[717]


def xp_change(p, before):
    level, xp, cap = before
    levels = p.me[34] - level
    check(levels in (0, 1), f'unexpected level change {levels}')
    return p.me.get(716, 0) - xp + levels * cap


def rest(p):
    while p.me[22] < p.me[28]:
        check(p.me[22], 'player died')
        p.receive()


def kill(p, number):
    rest(p)
    guid = find(p, VERMIN)
    before = progress(p)
    start = len(p.events)
    p.attack_until_dead(guid)
    packets = p.events[start:]
    credits = [unpack_from('<IIIIQ', body) for op, body in packets if op == 0x199 and u32(body) == CAMP]
    slot = p.quest_slot(CAMP)
    check(slot is not None, 'camp quest missing')
    state = p.me.get(199 + slot*3, 0)
    check(credits == [(CAMP, VERMIN, number, 10, guid)] and state & 63 == number,
          f'kill {number}, SMSG_QUESTUPDATE_ADD_KILL={credits}, log={state & 63}')
    logs = [u32(b, 8) for op, b in packets if op == 0x1d0 and b.startswith(pack('<Q', guid))]
    change = xp_change(p, before)
    check(logs == [change] and change > 0, f'kill {number} XP log={logs} change={change}')
    check(bool(state & (1 << 24)) == (number == 10), f'kill {number}, state={state:#x}')
    return guid, change


def wealth(p):
    return (progress(p), p.me.get(1176, 0), p.standing.copy(),
            {slot: (g, p.fields[g][14]) for slot, g in p.bags().items()})


def reward(p):
    giver = find(p, MCBRIDE)
    query = p.request(0x5c, pack('<I', CAMP), 0x5d, pack('<I', CAMP))
    copper = u32(query, 40)
    items = Counter()
    for offset in range(60, 100, 8):  # Four fixed rewards and choice zero.
        entry, count = unpack_from('<II', query, offset)
        if entry:
            items[entry] += count
    inventory = {entry: p.count(entry) for entry in items}
    before, money, standing, _ = wealth(p)
    body = p.turn_in(giver, CAMP)
    xp, paid = unpack_from('<II', body, 8)
    change = xp_change(p, before)
    logs = [u32(b, 8) for b in p.packets(0x1d0) if b[:8] == bytes(8)]
    check(xp > 0 and xp == change and logs == [xp], f'XP popup={xp}, change={change}, logs={logs}')
    delta = p.me.get(1176, 0) - money
    check(delta == paid == copper, f'copper offered={copper}, paid={paid}, change={delta}')
    for entry, count in items.items():
        check(p.count(entry) - inventory[entry] == count, f'wrong quantity for reward {entry}')
    indices = [u32(b, 4 + 8*i) for b in p.packets(0x124) for i in range(u32(b))]
    gains = {i: p.standing[i] - standing[i] for i in indices}
    check(gains and max(gains.values()) > 0 and len(set(indices)) == len(indices),
          f'SMSG_SET_FACTION_STANDING slots={indices} gains={gains}')
    return f'SMSG_QUESTGIVER_QUEST_COMPLETE XP +{xp}, copper +{delta}, standing {gains}, items {dict(items)}'


def fill_backpack(p):
    free = 16 - len(p.bags())
    if not free:
        return
    vendors = [g for g, kind in p.types.items()
               if kind == 3 and p.fields[g].get(147, 0) & 4 and p.fields[g].get(22)]
    for vendor in vendors:
        if vendor not in p.points:
            continue
        p.approach(vendor)
        stock = p.request(0x19e, pack('<Q', vendor), 0x19f, pack('<Q', vendor))
        for i in range(stock[8]):
            _, entry, _, available, price, _, bundle = unpack_from('<7I', stock, 9 + i*28)
            if available and bundle >= free and price <= p.me.get(1176, 0):
                p.buy(vendor, entry)
                for dest in range(23, 39):
                    if p.slot(dest):
                        continue
                    source = next(slot for slot, g in p.bags().items()
                                  if p.fields[g][3] == entry and p.fields[g][14] > 1)
                    p.send(0x10e, bytes([255, source, 255, dest, 1]))
                    p.collect()
                    check(p.slot(dest), f'could not split item {entry} into slot {dest}')
                return
    p.chat(f'.additem 25 {free}')


def full_bags(p):
    fill_backpack(p)
    check(len(p.bags()) == 16 and not any(p.slot(i) for i in range(19, 23)),
          f'backpack slots filled={len(p.bags())}/16, check GM permission')
    travel(p)
    for _ in range(8):
        rest(p)
        guid = find(p, VERMIN)
        p.attack_until_dead(guid)
        if not p.fields[guid].get(143, 0) & 1:
            continue
        _, items = p.open_loot(guid)
        for slot, entry, count in items:
            if p.count(entry):
                continue
            before = wealth(p)
            p.send(0x108, bytes([slot]))
            packets = p.collect()
            errors = [body[0] for op, body in packets if op == 0x112]
            check(errors == [50] and before == wealth(p) and not any(op == 0x162 for op, _ in packets),
                  f'entry={entry} inventory errors={errors}')
            p.release(guid)
            _, remaining = p.open_loot(guid)
            check((slot, entry, count) in remaining, f'entry={entry} missing on reopen')
            p.release(guid)
            return f'SMSG_INVENTORY_CHANGE_FAILURE 50, entry={entry} still on corpse'
        p.release(guid)
    raise ValueError('no new item type dropped in eight kills')


def run(walk):
    p = walk.player
    step = walk.step
    drops = []
    kills = []

    def introduction():
        giver = find(p, WILLEM)
        op, _ = p.gossip(giver)
        p.accept(giver, INTRO)
        return f'{opcode(op)}, quest={INTRO} in log'

    def deliver():
        p.move(ABBEY)
        p.turn_in(find(p, MCBRIDE), INTRO)
        return f'SMSG_QUESTGIVER_QUEST_COMPLETE quest={INTRO}'

    def accept():
        return p.accept(find(p, MCBRIDE), CAMP)

    def incomplete():
        giver = find(p, MCBRIDE)
        before = wealth(p)
        p.send(0x18e, pack('<QII', giver, CAMP, 0))
        packets = p.collect()
        check(not any(op == 0x191 for op, _ in packets) and p.quest_slot(CAMP) is not None
              and before == wealth(p), 'premature reward or changed state')
        return 'no completion, quest retained, XP, copper, reputation and items unchanged'

    def abandon():
        slot = p.quest_slot(CAMP)
        before = wealth(p)
        p.send(0x194, bytes([slot]))
        p.collect()
        check(p.quest_slot(CAMP) is None and before == wealth(p), 'quest retained or rewards changed')
        return f'SMSG_UPDATE_OBJECT slot={slot} cleared without reward'

    def fight():
        guid, xp = kill(p, 1)
        kills.append(guid)
        return f'health=0, SMSG_QUESTUPDATE_ADD_KILL 1/10, XP +{xp}'

    def loot():
        while True:
            guid = kills[-1]
            if p.fields[guid].get(143, 0) & 1:
                money, items = p.loot(guid)
                drops.extend(entry for _, entry, _ in items)
                if drops:
                    return f'SMSG_LOOT_REMOVED entries={drops}, copper +{money}, kills={len(kills)}'
            check(len(kills) < 10, 'no item dropped in ten kills')
            kills.append(kill(p, len(kills) + 1)[0])

    def sell():
        p.move(ABBEY)
        vendor = p.nearest(npc_flag=4)
        check(vendor, 'no visible vendor at the abbey')
        p.approach(vendor)
        p.request(0x19e, pack('<Q', vendor), 0x19f, pack('<Q', vendor))
        item = next(g for g in p.bags().values() if p.fields[g][3] in drops)
        return p.sell(vendor, item)

    def equip():
        weapon = p.slot(15)
        check(weapon, 'main hand empty')
        p.send(0x10b, bytes([255, 15, 255]))
        p.collect()
        check(not p.slot(15) and weapon in p.bags().values(), 'weapon not moved to backpack')
        return p.equip(next(i for i, g in p.bags().items() if g == weapon))

    def finish():
        if len(kills) < 10:
            travel(p)
        while len(kills) < 10:
            guid, _ = kill(p, len(kills) + 1)
            kills.append(guid)
            if p.me.get(1176, 0) < 10 and p.fields[guid].get(143, 0) & 1:
                p.loot(guid)
        return f'SMSG_QUESTUPDATE_ADD_KILL 10/10, complete bit set, level={p.me[34]}'

    def turn_in():
        p.move(ABBEY)
        return reward(p)

    def repeat():
        giver = find(p, MCBRIDE)
        before = wealth(p)
        p.send(0x18e, pack('<QII', giver, CAMP, 0))
        replies = p.collect()
        check(before == wealth(p) and not any(op in (0x191, 0x1d0, 0x124, 0x166) for op, _ in replies),
              'duplicate payout')
        return 'no second completion or change in XP, copper, reputation or items'

    step('list', 'Realm listed and authenticated', p.logon)
    step('create', 'new human warrior', p.create, needs=['list'])
    step('enter', 'self in World', p.enter, needs=['create'])
    step('willem', 'gossip and accept A Threat Within', introduction, needs=['enter'])
    step('mcbride', 'deliver quest 783 to Marshal McBride', deliver, needs=['willem'], timeout=45)
    step('accept', 'Kobold Camp Cleanup in log', accept, needs=['mcbride'])
    step('incomplete', 'no reward at 0/10', incomplete, needs=['accept'])
    step('abandon', 'quest removed without reward', abandon, needs=['accept'])
    step('reaccept', 'quest available again', accept, needs=['abandon'])
    step('travel', 'reach visible Kobold Vermin', lambda: travel(p), needs=['reaccept'], timeout=60)
    step('fight', 'one kill, one credit and matching XP', fight, needs=['travel'], timeout=100)
    step('loot', 'loot reaches bags and purse once', loot, needs=['fight'], timeout=600)
    step('sell', 'one drop sold for its quoted value', sell, needs=['loot'], timeout=90)
    step('equip', 'move weapon to backpack and equip it', equip, needs=['fight'])
    step('objective', 'ten single credits with matching XP', finish, needs=['fight'], timeout=720)
    step('reward', 'one completion, XP, money, items and reputation', turn_in, needs=['objective'], timeout=90)
    step('repeat', 'replay pays nothing', repeat, needs=['reward'])
    step('full_bags', 'inventory full, loot stays on corpse', lambda: full_bags(p),
         needs=['objective'], timeout=600)
