"""Human Warlock and a Mage duelling partner. Use two dedicated GM Accounts."""

import math
from struct import pack, unpack_from
import time

from headless import cast, packed_guid, spell_go_parts, spell_id
from walk_client import check
from walk_wire import u32

DRUSILLA, CROWE, GIMRIZZ = 459, 906, 5612
TOME, BOOK = 1598, 6785
IMPROVED_CORRUPTION = 17810
IMP, DRAIN, CORRUPTION, BOLT, PERCEPTION = 688, 689, 172, 695, 20600
ATTACK, FOLLOW, STAY, PASSIVE = 0x07000002, 0x07000001, 0x07000000, 0x06000000


def initial_spells(p):
    body = p.packets(0x12a)[-1]
    count, = unpack_from('<H', body, 1)
    return [unpack_from('<H', body, 3 + 4*i)[0] for i in range(count)]


def skill(p, line):
    for i in range(718, 1102, 3):
        if p.me.get(i, 0) & 0xffff == line:
            value = p.me[i + 1]
            return value & 0xffff, value >> 16
    raise ValueError(f'missing skill line {line}')


def teleport(p, town):
    p.chat(f'.tele {town}')
    acks = [b for b in p.packets(0xc7) if packed_guid(b) == p.guid]
    check(acks, f'no teleport to {town}, check GM permission')
    body = acks[-1]
    p.point = unpack_from('<fff', body, 13 + body[0].bit_count())
    p.collect()
    return f'{town} {tuple(round(x) for x in p.point)}'


def visit(p, entry):
    p.collect()
    while not (trainer := p.nearest(entry)):
        time.sleep(1)
        p.collect()
    p.approach(trainer)
    return trainer


def offers(p, trainer):
    guid = pack('<Q', trainer)
    body = p.request(0x1b0, guid, 0x1b1, guid)
    rows = (unpack_from('<IBI8xB', body, 16 + 38*i) for i in range(u32(body, 12)))
    return {offer: (state, cost, level) for offer, state, cost, level in rows}


def purchase(p, trainer, offer, spell, refusal=None):
    state, cost, level = offers(p, trainer)[offer]
    before = p.me.get(1176, 0)
    pair = pack('<QI', trainer, offer)
    p.send(0x1b2, pair)
    replies = p.collect()
    paid = before - p.me.get(1176, 0)
    learned = [u32(b) for op, b in replies if op == 0x12b]
    failures = [u32(b, 12) for op, b in replies if op == 0x1b4 and b.startswith(pair)]
    successes = replies.count((0x1b3, pair))
    after = offers(p, trainer)[offer][0]
    detail = (f'offer={offer} level={level} state={state}->{after} cost={cost} paid={paid} '
              f'learned={learned} successes={successes} refusals={failures}')
    if refusal is None:
        check(state == 0 and after == 2 and paid == cost > 0 and learned == [spell]
              and successes == 1 and not failures, detail)
    else:
        check(state == after and paid == 0 and not learned and not successes
              and failures == [refusal] and not any(op == 0x12c for op, _ in replies), detail)
    return detail


def learn(p):
    before = p.me.get(1102, 0)
    p.send(0x251, pack('<II', 1003, 0))
    p.collect()
    after = p.me.get(1102, 0)
    learned = [u32(b) for b in p.packets(0x12b)]
    detail = f'points={before}->{after} learned={learned}'
    check(before == after + 1 and learned == [IMPROVED_CORRUPTION], detail)
    return detail


def refund(p, trainer):
    op, menu = p.gossip(trainer)
    check(op == 0x17d and b'unlearn my talents' in menu, 'talent reset missing from gossip')
    guid = pack('<Q', trainer)
    confirm = p.request(0x17c, guid + pack('<I', 1), 0x17d, guid)
    check(b'Yes. I do.' in confirm, 'missing talent reset confirmation')
    quote = p.request(0x17c, guid + pack('<I', 0), 0x2aa, guid)
    before, points = p.me[1176], p.me.get(1102, 0)
    p.send(0x2aa, guid)
    p.collect()
    paid = before - p.me[1176]
    removed = [unpack_from('<H', b)[0] for b in p.packets(0x203)]
    gained = p.me.get(1102, 0) - points
    detail = f'quoted={u32(quote, 8)} paid={paid} removed={removed} points=+{gained}'
    check(paid == u32(quote, 8) == 10000 and removed == [IMPROVED_CORRUPTION] and gained == 1, detail)
    return detail


def guid_pair(body):
    first = packed_guid(body)
    pos = 1 + body[0].bit_count()
    return first, packed_guid(body[pos:]), body[pos + 1 + body[pos].bit_count():]


def casts(p, op, spell):
    return [b for b in p.packets(op) if packed_guid(b) == p.guid and spell_id(b) == spell]


def results(p, spell):
    return [b[4:].hex() for b in p.packets(0x130) if u32(b) == spell]


def interrupt(p, target):
    p.send(0x12e, cast(BOLT, target))
    p.collect()
    starts = casts(p, 0x131, BOLT)
    check(len(starts) == 1, f'Shadow Bolt starts={len(starts)} results={results(p, BOLT)}')
    duration = u32(guid_pair(starts[0])[2], 6)
    x, y, z = p.point
    p.move((x - 2, y, z))
    time.sleep(duration / 1000)
    p.collect()
    detail = f'cast={duration}ms results={results(p, BOLT)} launches={len(casts(p, 0x132, BOLT))}'
    check(duration > 0 and results(p, BOLT) == ['0223'] and not casts(p, 0x132, BOLT), detail)
    return detail


def cooldown(p):
    for delay in (0, 2):
        time.sleep(delay)
        p.send(0x12e, cast(PERCEPTION))
        p.collect()
    detail = f'Perception results={results(p, PERCEPTION)} launches={len(casts(p, 0x132, PERCEPTION))}'
    check(results(p, PERCEPTION) == ['00', '023c'] and len(casts(p, 0x132, PERCEPTION)) == 1, detail)
    return detail


def cast_on_target(p, target, spell):
    for _ in range(3):
        start = len(p.events)
        p.send(0x12e, cast(spell, target))
        while True:
            op, body = p.receive()
            if op == 0x130 and u32(body) == spell:
                check(body[4:] == b'\0', f'spell={spell} result={body[4:].hex()}')
            if op == 0x132 and packed_guid(body) == p.guid and spell_id(body) == spell:
                hits, misses, _ = spell_go_parts(body)
                if target in hits:
                    return start
                check(any(g == target and reason in (1, 2) for g, reason in misses),
                      f'spell={spell} hits={hits} misses={misses}')
                time.sleep(2)
                p.collect()
                break
    raise ValueError(f'three misses for spell {spell}')


def channel(p, target):
    start = cast_on_target(p, target, DRAIN)
    if not any(op == 0x13a for op, _ in p.events[start:]):
        p.wait(0x13a)
    p.collect()
    packets = p.events[start:]
    starts = [u32(b, 4) for op, b in packets if op == 0x139 and u32(b) == DRAIN]
    ends = [u32(b) for op, b in packets if op == 0x13a]
    damage = (b for op, b in packets if op == 0x250)
    ticks = [u32(data, 4) for dest, src, data in map(guid_pair, damage)
             if dest == target and src == p.guid and u32(data) == DRAIN and data[17]]
    detail = f'Drain Life durations={starts} updates={ends} damage={ticks}'
    check(starts == [5000] and ends == [0] and len(ticks) == 5 and all(ticks), detail)
    return detail


def periodic(p, target):
    cast_on_target(p, target, CORRUPTION)
    time.sleep(16)
    p.collect()
    ticks = [u32(data, 12) for dest, src, data in map(guid_pair, p.packets(0x24e))
             if dest == target and src == p.guid and unpack_from('<III', data) == (CORRUPTION, 1, 3)]
    check(len(ticks) == 4 and all(ticks), f'Corruption damage={ticks}')
    return f'Corruption damage={ticks}'


def imp_bar(p):
    p.send(0x279)
    replies = p.collect()
    bars = [b for op, b in replies if op == 0x179 and len(b) >= 56]
    check(len(bars) == 1, f'CMSG_REQUEST_PET_INFO returned {len(bars)} pet bars')
    body = bars[0]
    pet, = unpack_from('<Q', body)
    unit = p.fields.get(pet, {})
    check(unit.get(3) == 416 and unit.get(22) and unit.get(12) == p.guid and unit.get(139),
          f'Imp entry={unit.get(3)} health={unit.get(22)} owner={unit.get(12)} number={unit.get(139)}')
    return pet, body[12], body[13], unpack_from('<10I', body, 16)


def summon(p, commands=(ATTACK, FOLLOW, STAY)):
    p.send(0x12e, cast(IMP))
    while not casts(p, 0x132, IMP):
        p.receive()
        check(not results(p, IMP) or results(p, IMP) == ['00'], f'Summon Imp results={results(p, IMP)}')
    p.collect()
    pet, _, _, buttons = imp_bar(p)
    check(buttons[:3] == commands and PASSIVE in buttons, f'Imp bar={buttons}')
    return pet


def order(p, pet, action):
    p.send(0x175, pack('<QIQ', pet, action, 0))
    guid, react, command, _ = imp_bar(p)
    detail = f'Imp react={react} command={command}'
    check(guid == pet and (react == 0 if action == PASSIVE else command == action & 0xff), detail)
    return detail


def find_boar(p):
    p.collect()
    while not (target := p.nearest(113)):
        time.sleep(1)
        p.collect()
    return target


def attack(p, pet):
    target = find_boar(p)
    p.send(0x175, pack('<QIQ', pet, ATTACK, target))
    p.collect()
    check(any(b.startswith(pack('<Q', pet)) for b in p.packets(0x13c) + p.packets(0x324)),
          'no attack reaction from Imp')
    return target


def death(p, pet, boar):
    for _ in range(4):
        if not p.fields.get(pet, {}).get(22) or pack('<QQ', boar, pet) in p.packets(0x143):
            break
        p.send(0x175, pack('<QIQ', pet, 0x81000000 | 3110, boar))  # Firebolt rank 1
        time.sleep(3)
        p.collect()
    check(pack('<QQ', boar, pet) in p.packets(0x143),
          f'no boar attack on Imp, Firebolt errors={[b.hex() for b in p.packets(0x138)]}')
    while p.fields.get(pet, {}).get(22):
        p.receive()
        check(p.me[22], 'Warlock died')
    check(p.fields.get(pet, {}).get(22) == 0, 'Imp vanished without reaching zero health')
    return f'Imp health=0, Warlock health={p.me[22]}'


def run(walk):
    p = walk.player
    step = walk.step
    saved = {}

    def enter():
        result = p.enter()
        saved['book'] = initial_spells(p)
        check(686 in saved['book'] and IMP not in saved['book'], 'wrong starter spells')
        return result

    def trainer():
        saved['trainer'] = visit(p, DRUSILLA)
        rows = offers(p, saved['trainer'])
        check(rows.get(1374) == (0, 10, 1) and rows.get(1381) == (1, 100, 6), f'offers={rows}')
        return f'{len(rows)} offers, Immolate 10 copper, Shadow Bolt rank 2 requires level 6'

    def prepare():
        p.chat('.gm off')
        p.chat('.money 50000')
        p.chat('.level 2')
        check(p.me[34] == 2 and p.me.get(1176) == 50000, 'check GM permission')
        return 'level 2, 50000 copper'

    def tome():
        p.chat(f'.additem {BOOK} 1')
        check(p.count(BOOK) == 1, 'missing Powers of the Void')
        return 'one copy of Powers of the Void'

    def imp_quest():
        p.turn_in(saved['trainer'], TOME)
        check(p.packets(0x12b) == [pack('<I', IMP)] and not p.count(BOOK), 'quest did not teach Imp')
        return 'book consumed, learned 688'

    def first_imp():
        pet = saved['pet'] = summon(p)
        saved['number'] = p.fields[pet][139]
        return f'Imp health={p.fields[pet][22]}, ten buttons'

    def field():
        p.move((-9525, 6, 61))
        dest = p.points[find_boar(p)]
        distance = math.dist(p.point, dest)
        fraction = max(0, 1 - 14 / max(distance, 1))
        p.move(tuple(a + (b - a) * fraction for a, b in zip(p.point, dest)))
        return 'Stonetusk Boar near Goldshire'

    def send_attack():
        saved['boar'] = attack(p, saved['pet'])
        return 'Imp acknowledged attack on Stonetusk Boar'

    def level():
        p.chat('.level 16')
        check(p.me[34] == 16 and p.me.get(1102) == 7, f'level={p.me[34]} points={p.me.get(1102)}')
        return 'level 16, seven talent points'

    def goldshire():
        p.move((-9472, -6, 50))
        return purchase(p, visit(p, CROWE), 1393, 702)

    def kharanos():
        saved['advanced'] = visit(p, GIMRIZZ)
        rows = offers(p, saved['advanced'])
        check(all(key in rows for key in (1367, 1381, 6221)), 'missing Warlock lessons')
        return f'{len(rows)} offers including Drain Life and Corruption'

    def partner():
        check(len(walk.clients) >= 2, 'second GM Account required')
        q = saved['mage'] = walk.clients[1]
        q.logon()
        q.create(job=8)
        q.enter()
        q.chat('.gm off')
        q.chat('.level 16')
        check(q.me[34] == 16, 'check Mage GM permission')
        teleport(q, 'goldshire')
        teleport(p, 'goldshire')
        x, y, z = p.point
        q.move((x - 12, y, z))
        p.move((x - 1, y, z))
        q.collect()
        check(q.guid in p.fields and p.guid in q.fields, 'duelists cannot see one another')
        return 'two level 16 duelists in Goldshire'

    def duel():
        q = saved['mage']
        while p.me.get(46, 0) & 0x80000:
            p.receive()
        cast_on_target(p, q.guid, 7266)
        p.collect()
        q.collect()
        requests = [b for b in q.packets(0x167) if b[8:] == pack('<Q', p.guid)]
        check(len(requests) == 1, f'duel requests={len(requests)}, results={results(p, 7266)}')
        flag = requests[0]
        saved['flag'] = flag[:8]
        q.request(0x16c, flag[:8], 0x2b7)
        while not p.me.get(196):
            p.receive()
        return 'duel active'

    def resummon():
        pet = saved['new_pet'] = summon(p)
        check(pet != saved['pet'] and saved['number'] == p.fields[pet][139], 'Imp identity changed')
        return f'new live GUID, same pet number, health={p.fields[pet][22]}'

    def opponent():
        q, pet = saved['mage'], saved['new_pet']
        q.collect()
        check(pet in q.fields, 'Imp not visible to Mage')
        q.approach(pet)
        q.send(0x12e, cast(133, pet))
        q.collect()
        check(casts(q, 0x131, 133), f'Mage Fireball on Imp results={results(q, 133)}')
        q.send(0x12f, pack('<I', 133))
        q.collect()
        return 'Mage started Fireball on opposing Imp'

    def concede():
        q = saved['mage']
        q.send(0x16d, saved['flag'])
        p.wait(0x16a)
        return 'duel complete'

    def pet_buttons():
        pet, react, command, buttons = imp_bar(p)
        check(pet == saved['new_pet'], 'wrong active pet')
        p.send(0x174, pack('<QIIII', pet, 0, buttons[1], 1, buttons[0]))
        expected = (buttons[1], buttons[0], *buttons[2:])
        saved['bar'] = react, command, expected
        check(imp_bar(p)[1:] == saved['bar'], 'pet buttons did not swap')
        return 'Follow and Attack swapped'

    def set_actions():
        buttons = list(p.buttons)
        for slot, spell in enumerate((BOLT, DRAIN, CORRUPTION, IMP), 116):
            buttons[slot] = spell
            p.send(0x128, pack('<BI', slot, spell))
        p.collect()
        saved['buttons'] = tuple(buttons)
        saved['money'] = p.me[1176]
        return f'slots 116–119={buttons[116:]}'

    def reconnect():
        p.logon()
        check(p.roster().get(p.name, ())[:4] == (p.guid, 1, 9, 16), 'Warlock missing or changed')
        p.enter()
        saved['restored'] = initial_spells(p)
        return 'same level 16 Warlock'

    def bars():
        changed = [i for i, button in enumerate(p.buttons) if button != saved['buttons'][i]]
        check(not changed, f'changed slots={changed}')
        return 'all 120 buttons match'

    def spells():
        expected = saved['book'] + [348, BOLT, IMP, CORRUPTION, DRAIN, IMPROVED_CORRUPTION]
        if walk.results['goldshire'] == 'pass':
            expected.append(702)
        book = saved['restored']
        detail = f'missing={set(expected)-set(book)} extra={set(book)-set(expected)}'
        check(sorted(book) == sorted(expected), detail)
        check(p.me[1176] == saved['money'], f'copper={p.me[1176]} expected={saved["money"]}')
        return f'{len(book)} spells, both Shadow Bolt ranks, copper={p.me[1176]}'

    def skills():
        lines = {line: skill(p, line) for line in (95, 173, 354, 593, 183)}
        check(all(cap == 80 and 0 < rank <= cap for rank, cap in lines.values()), f'skills={lines}')
        return f'skills={lines}'

    def talent():
        points = p.me.get(1102, 0)
        known = saved['restored'].count(IMPROVED_CORRUPTION)
        check(points == 6 and known == 1, f'points={points}, talent spells={known}')
        return 'one rank of Improved Corruption, six points left'

    def pet_saved():
        pet, *bar = imp_bar(p)
        check(p.fields[pet][139] == saved['number'] and tuple(bar) == saved['bar'],
              f'Imp number={p.fields[pet][139]} bar={bar}')
        return 'same Imp, stance and all ten pet buttons'

    def recover_bar():
        summon(p, saved['bar'][2][:3])
        return pet_saved()

    step('list', 'Realm listed', p.logon)
    step('create', 'new human Warlock', lambda: p.create(job=9), needs=['list'])
    step('enter', 'starter Shadow Bolt', enter, needs=['create'])
    step('trainer', 'Drusilla lists prices and levels', trainer, needs=['enter'], timeout=60)
    step('poor', 'refuse unaffordable Immolate', lambda: purchase(p, saved['trainer'], 1374, 348, 1),
         needs=['trainer'])
    step('prepare', 'fund training and Imp fight', prepare, needs=['enter'], assisted=True)
    step('low', 'refuse rank 2 below level 6', lambda: purchase(p, saved['trainer'], 1381, BOLT, 2),
         needs=['trainer', 'prepare'])
    step('train', 'buy Immolate once', lambda: purchase(p, saved['trainer'], 1374, 348),
         needs=['trainer', 'prepare'])
    step('repeat', 'no second lesson or fee', lambda: purchase(p, saved['trainer'], 1374, 348, 2),
         needs=['train'])
    step('accept', 'accept The Stolen Tome', lambda: p.accept(saved['trainer'], TOME), needs=['trainer'])
    step('tome', 'supply quest item', tome, needs=['accept'], assisted=True)
    step('reward', 'learn Summon Imp', imp_quest, needs=['tome'])
    step('travel', 'reach Goldshire', lambda: teleport(p, 'goldshire'), needs=['enter'], assisted=True)
    step('field', 'approach a Stonetusk Boar', field, needs=['travel'], timeout=120)
    step('summon', 'living Imp with pet bar', first_imp, needs=['reward', 'field'])
    for name, action in [('stay', STAY), ('follow', FOLLOW), ('passive', PASSIVE)]:
        step(name, f'Imp accepts {name}', lambda: order(p, saved['pet'], action), needs=['summon'])
    step('attack', 'attack a boar', send_attack, needs=['summon'], timeout=120)
    step('death', 'boar kills Imp', lambda: death(p, saved['pet'], saved['boar']), needs=['attack'], timeout=80)
    step('level', 'unlock talents', level, needs=['enter'], assisted=True)
    step('goldshire', 'Crowe teaches Curse of Weakness', goldshire, needs=['level', 'travel'], timeout=95)
    step('kharanos', 'reach Kharanos', lambda: teleport(p, 'kharanos'), needs=['level'], assisted=True)
    step('gimrizz', 'list advanced lessons', kharanos, needs=['kharanos'], timeout=60)
    step('drain', 'train Drain Life', lambda: purchase(p, saved['advanced'], 1367, DRAIN),
         needs=['gimrizz'])
    step('rank', 'train Shadow Bolt rank 2', lambda: purchase(p, saved['advanced'], 1381, BOLT),
         needs=['gimrizz'])
    step('corruption', 'train Corruption', lambda: purchase(p, saved['advanced'], 6221, CORRUPTION),
         needs=['gimrizz'])
    step('spend', 'spend one talent point', lambda: learn(p), needs=['level'])
    step('reset', 'pay quoted fee and recover point', lambda: refund(p, saved['advanced']),
         needs=['spend', 'gimrizz'])
    step('relearn', 'buy same rank again', lambda: learn(p), needs=['reset'])
    step('partner', 'arrange Mage opponent', partner, needs=['level'], assisted=True, timeout=45)
    step('duel', 'Mage accepts challenge', duel, needs=['partner'], timeout=45)
    step('interrupt', 'movement interrupts rank 2', lambda: interrupt(p, saved['mage'].guid),
         needs=['duel', 'rank'])
    step('channel', 'five seconds and five Drain Life ticks', lambda: channel(p, saved['mage'].guid),
         needs=['duel', 'drain'], timeout=30)
    step('periodic', 'four Corruption ticks', lambda: periodic(p, saved['mage'].guid),
         needs=['duel', 'corruption'], timeout=40)
    step('cooldown', 'refuse second Perception', lambda: cooldown(p), needs=['enter'])
    step('resummon', 'same Imp lives again', resummon, needs=['death'])
    step('opponent', 'opposing Mage can target Imp', opponent, needs=['duel', 'resummon'])
    step('concede', 'end duel', concede, needs=['duel'])
    step('pet_buttons', 'swap two pet buttons', pet_buttons, needs=['resummon'])
    step('buttons', 'bind four spells', set_actions, needs=['rank', 'drain', 'corruption', 'reward'])
    step('logout', 'logout complete', p.logout, needs=['enter'], timeout=40)
    step('reconnect', 'same Warlock', reconnect, needs=['logout'])
    step('saved_buttons', 'all player slots retained', bars, needs=['reconnect', 'buttons'])
    step('saved_spells', 'exact spellbook and balance', spells, needs=['reconnect', 'buttons'])
    step('skills', 'level 16 skill caps', skills, needs=['reconnect'])
    step('saved_talent', 'rank and points retained', talent, needs=['reconnect', 'relearn'])
    step('saved_pet', 'active Imp and edited bar retained', pet_saved, needs=['reconnect', 'pet_buttons'])
    if walk.results['saved_pet'] == 'fail':
        step('recover_bar', 'manual summon recovers the edited bar', recover_bar, needs=['reconnect'])
