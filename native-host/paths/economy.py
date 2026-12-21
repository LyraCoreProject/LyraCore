"""Three GM Accounts. Resume the same Characters with WALK_ECONOMY_RESUME=<report>/economy.json."""

from collections import Counter
from functools import partial
import json
import math
import os
from pathlib import Path
from struct import pack, unpack_from
import time

from walk_client import check
from walk_wire import u32


HALL = (-4963.19, -904.62, 505.17)
BOX = (-4910.38, -976.21, 501.41)
TRADE, OTHER, GIFT, COD, SALE, CANCEL, EXPIRE, PARCEL = 2901, 5956, 7005, 6219, 6367, 6365, 6366, 6256


def stamp():
    return int(time.monotonic() * 1000) & 0xffffffff


def arrange(p, entries):
    p.chat('.money 10000')
    for entry in entries:
        p.chat(f'.additem {entry}')
    p.chat('.tele ironforge')
    teleports = p.packets(0xc7)
    check(teleports, 'no Ironforge teleport, check GM permission')
    body = teleports[-1]
    p.point = unpack_from('<fff', body, 13 + body[0].bit_count())
    check(p.me.get(1176) == 10000 and all(p.count(entry) == 1 for entry in entries),
          f'copper={p.me.get(1176)} items={[(e, p.count(e)) for e in entries]}')


def speed(p):
    p.chat('.speed 5')
    for body in p.packets(0xe2):
        counter = u32(body, 1 + body[0].bit_count())
        p.send(0xe3, pack('<QIIIffffI', p.guid, counter, 0, stamp(), *p.point, 0, 0) + body[-4:])
    p.collect()


def travel(players, dest):
    start = [p.point for p in players]
    steps = math.ceil(max(math.dist(point, dest) for point in start) / 8)
    if not steps:
        return
    for i in range(steps + 1):
        if i:
            time.sleep(0.28)
        for p, point in zip(players, start):
            p.point = tuple(a + (b - a) * i / steps for a, b in zip(point, dest))
            facing = math.atan2(dest[1] - point[1], dest[0] - point[0])
            p.send(0xb5 if not i else 0xb7 if i == steps else 0xee,
                   pack('<IIffffI', int(i < steps), stamp(), *p.point, facing, 0))
    for p in players:
        p.collect()


def mailbox(p):
    guid = next((g for g, kind in p.types.items() if kind == 5 and p.fields[g].get(21) == 19
                 and g in p.points and math.dist(p.point, p.points[g]) < 5), None)
    check(guid, f'no mailbox at {p.point}')
    return guid


def inbox(p, owner):
    body = p.request(0x23a, pack('<Q', mailbox(p)), 0x23b)
    offset = 1
    for _ in range(body[0]):
        number, kind = unpack_from('<IB', body, offset)
        sender, = unpack_from('<Q' if not kind else '<I', body, offset + 5)
        offset += 9 if kind else 13
        end = body.index(0, offset)
        subject = body[offset:end].decode()
        offset = end + 1
        entry, stack = u32(body, offset + 12), body[offset + 28]
        money, cod, flags = unpack_from('<III', body, offset + 41)
        yield number, ('mail', owner, kind, sender, subject, entry, stack, money, cod, flags)
        offset += 61
    check(offset == len(body), f'mail list decoded {offset}/{len(body)} bytes')


def one(values, description):
    matches = list(values)
    check(len(matches) == 1, f'{description} matches={matches}')
    return matches[0]


def item(p, entry):
    return one((g for g in p.bags().values() if p.fields[g][3] == entry), f'item {entry}')


def letter(owner, sender, subject, entry=0, money=0, cod=0, flags=4, kind=0):
    return ('mail', owner, kind, sender, subject, entry, int(bool(entry)), money, cod, flags)


def inventory(players):
    result = Counter()
    seen = set()
    for owner, p in enumerate(players):
        p.collect()
        result['coin', owner] = p.me.get(1176, 0)
        for slot in range(39):
            guid = p.slot(slot)
            if guid:
                check(guid not in seen, f'duplicate item GUID {guid}')
                seen.add(guid)
                fields = p.fields[guid]
                result['bag', owner, guid, fields[3]] = fields[14]
    return result


def compare(expected, actual):
    check(expected == actual, f'missing={dict(expected-actual)} extra={dict(actual-expected)}')


def totals(state):
    money = items = 0
    for key, n in state.items():
        if key[0] == 'coin':
            money += n
        elif key[0] == 'bag':
            items += n
        elif key[0] == 'mail':
            money += key[7] * n
            items += key[6] * n
        elif key[0] == 'auction':
            money += key[-1] * n
            items += key[4] * n
    return money, items


def summary(state):
    money, items = totals(state)
    return f'visible {money}c, {items} items'


def reconnect(p, guid):
    p.logon()
    p.name, p.identity = one(((name, row) for name, row in p.roster().items() if row[0] == guid),
                             f'Character {guid}')
    p.guid = guid
    p.enter()


def status(p, code):
    body = p.wait(0x120)
    check(u32(body) == code, f'trade status={body.hex()}, expected {code}')
    return body


def offer(p, partner, entry, copper):
    guid = item(p, entry)
    slot = next(s for s, g in p.bags().items() if g == guid)
    p.send(0x11d, bytes([0, 255, slot]))
    p.send(0x11f, pack('<I', copper))
    p.collect()
    partner.collect()
    views = partner.packets(0x121)
    check(views, f'no trade view for {entry}')
    view = views[-1]
    observed = (view[0], u32(view, 9), u32(view, 18), u32(view, 26))
    check(observed == (1, copper, entry, 1), f'partner view={observed}')
    return guid


def trade(book, action):
    a, b, _ = book.players
    before = book.read()
    a.send(0x116, pack('<Q', b.guid))
    check(status(b, 1) == pack('<IQ', 1, a.guid), 'wrong trade partner')
    b.send(0x117)
    status(a, 2)
    status(b, 2)
    left = offer(a, b, TRADE, 50)
    right = offer(b, a, OTHER, 25)
    expected = before.copy()
    if action == 'cancel':
        a.send(0x11c)
        status(a, 3)
        status(b, 3)
    else:
        time.sleep(1.1)
        a.send(0x11a, bytes(4))
        status(b, 4)
        if action == 'disconnect':
            a.close()
            reconnect(a, a.guid)
            status(b, 3)
        else:
            b.send(0x11a, bytes(4))
            status(a, 4)
            status(a, 8)
            status(b, 8)
            for owner, guid, entry, copper in [(0, left, TRADE, 50), (1, right, OTHER, 25)]:
                expected['bag', owner, guid, entry] -= 1
                expected['bag', 1 - owner, guid, entry] += 1
                expected['coin', owner] -= copper
                expected['coin', 1 - owner] += copper
    return book.verify(before, expected) + f', GUIDs {left}, {right}'


def mail_action(book, row, action, original=0):
    before = book.read()
    _, owner, kind, sender, subject, entry, stack, money, cod, flags = row
    p = book.players[owner]
    number = one((mid for mid, value in book.mail.items() if value == row), f'mail {row}')
    request = pack('<QI', mailbox(p), number)
    reply = p.request({1: 0x245, 2: 0x246, 3: 0x248}[action], request, 0x239)
    answer = pack('<III', number, action, 0)
    if action == 2:
        answer += pack('<II', entry, stack)
    check(reply == answer, f'mail result={reply.hex()} expected={answer.hex()}')
    expected = before.copy()
    expected[row] -= 1
    if action == 3:
        expected[letter(0, p.guid, subject, money=money, flags=2)] += 1
    else:
        expected[letter(owner, sender, subject, flags=flags, kind=kind)] += 1
        expected['coin', owner] += money - cod
        if entry:
            p.collect()
            guid = item(p, entry)
            expected['bag', owner, original or guid, entry] += stack
        if cod:
            expected[letter(0, p.guid, subject, money=cod, flags=8)] += 1
    result = book.verify(before, expected)
    if action != 3:
        retry = p.request(0x245 if action == 1 else 0x246, request, 0x239)
        check(retry[:12] == pack('<III', number, action, 0 if action == 1 else 6),
              f'retry mail result={retry.hex()}')
        book.verify(expected, expected)
    return result + f', mail {number}'


def identity(book, owner, entry):
    old = book.originals[entry]
    new = item(book.players[owner], entry)
    check(old == new, f'entry={entry} listed GUID {old}, collected GUID {new}')
    return f'entry={entry}, GUID {new}'


def auctioneer(p):
    for _ in range(30):
        p.collect()
        npc = p.nearest(npc_flag=4096)
        if npc and math.dist(p.point, p.points[npc]) < 5:
            reply = p.request(0x255, pack('<Q', npc), 0x255, pack('<Q', npc))
            check(u32(reply, 8) == 2, f'house={u32(reply, 8)}')
            return npc
        time.sleep(1)
    raise ValueError(f'no living Ironforge auctioneer at {p.point}')


def listings(players, npcs):
    result = Counter()
    for owner, (p, npc) in enumerate(zip(players, npcs)):
        body = p.request(0x259, pack('<QI', npc, 0), 0x25d)
        count = u32(body)
        check(len(body) == 8 + count * 64 and u32(body, len(body) - 4) == count,
              f'incomplete auction list count={count}')
        for i in range(count):
            values = unpack_from('<7IQ4IQI', body, 4 + 64 * i)
            number, entry, _, _, _, stack, _, seller, start, _, buyout, _, bidder, bid = values
            check(seller == p.guid, f'wrong seller {seller}')
            result['auction', owner, number, entry, stack, start, buyout, bidder, bid] += 1
    return result


def deposit(p, entry, guid):
    body = p.request(0x56, pack('<IQ', entry, guid), 0x58, pack('<I', entry))
    offset = 12
    for _ in range(4):
        offset = body.index(0, offset) + 1
    price = u32(body, offset + 16)
    check(price >= 20, f'no measurable deposit for {entry}, sell price={price}')
    return price * 5 // 100


def auction_mail(owner, entry, action, money=0):
    return letter(owner, 2, f'{entry}:0:{action}', 0 if money else entry, money, kind=2)


def auction(book, entry, action, actor=0, price=0):
    before = book.read()
    npcs = book.hall()
    compare(book.auctions, listings(book.players, npcs))
    p = book.players[actor]
    npc = npcs[actor]
    expected = before.copy()
    if action == 'list':
        guid = item(p, entry)
        fee = deposit(p, entry, guid)
        reply = p.request(0x256, pack('<QQIII', npc, guid, 100, 500, 120), 0x25b)
        number = u32(reply)
        check(number and reply == pack('<III', number, 0, 0), f'list result={reply.hex()}')
        book.deposits[entry] = fee
        book.originals[entry] = guid
        if entry == EXPIRE:
            book.expires = time.time() + 7200
        expected['coin', 0] -= fee
        expected['bag', 0, guid, entry] -= 1
        expected['auction', 0, number, entry, 1, 100, 500, 0, 0] += 1
        detail = f'deposit {fee}c'
    else:
        row = one((key for key in book.auctions if key[3] == entry), f'auction entry {entry}')
        number, bidder, bid = row[2], row[-2], row[-1]
        expected[row] -= 1
        if bid:
            owner = one((i for i, peer in enumerate(book.players) if peer.guid == bidder), 'bidder')
            expected[auction_mail(owner, entry, 4 if action == 'cancel' else 0, bid)] += 1
        if action == 'cancel':
            reply = p.request(0x257, pack('<QI', npc, number), 0x25b)
            check(reply == pack('<III', number, 1, 0), f'cancel result={reply.hex()}')
            book.fees += bid // 20 + book.deposits[entry]
            expected['coin', 0] -= bid // 20
            expected[auction_mail(0, entry, 5)] += 1
            detail = f'cut {bid // 20}c, deposit forfeited'
        else:
            reply = p.request(0x25a, pack('<QII', npc, number, price), 0x25b)
            check(reply[:12] == pack('<III', number, 2, 0), f'bid result={reply.hex()}')
            expected['coin', actor] -= price
            if price == 500:
                book.fees += price // 20
                proceeds = price - price // 20 + book.deposits[entry]
                expected[auction_mail(actor, entry, 1)] += 1
                expected[auction_mail(0, entry, 2, proceeds)] += 1
                detail = f'proceeds {proceeds}c, cut {price // 20}c'
            else:
                expected[row[:-2] + (p.guid, price)] += 1
                detail = f'bid {price}c'
    return book.verify(before, expected) + f', auction {number}, {detail}'


class Economy:
    def __init__(self, players):
        self.players = players
        self.pending = {}
        self.auctions = Counter()
        self.deposits = {}
        self.originals = {}
        self.expires = self.parcel_due = None
        self.fees = 0

    def hall(self):
        travel(self.players, HALL)
        return [auctioneer(p) for p in self.players]

    def read(self):
        travel(self.players, BOX)
        state = inventory(self.players)
        self.mail = {}
        for i, p in enumerate(self.players):
            for number, row in inbox(p, i):
                check(number not in self.mail, f'repeated mail id={number}')
                self.mail[number] = row
                state[row] += 1
        state.update(self.auctions)
        return state

    def verify(self, before, expected):
        self.auctions = listings(self.players, self.hall())
        actual = self.read()
        compare(expected, actual)
        self.balance(actual)
        return f'{summary(before)} -> {summary(actual)}'

    def send(self, subject, entry=0, money=0, cod=0, missing=False):
        a, b, _ = self.players
        before = self.read()
        target = 'Zzxqzzxqxzz' if missing else b.name
        guid = item(a, entry) if entry else 0
        data = pack('<Q', mailbox(a)) + target.encode() + b'\0' + subject.encode() + b'\0\0'
        reply = a.request(0x238, data + pack('<IIQIIII', 0, 0, guid, money, cod, 0, 0), 0x239)
        expected = before.copy()
        check(reply == pack('<III', 0, 0, 4 if missing else 0), f'SEND_MAIL_RESULT={reply.hex()}')
        if not missing:
            self.fees += 30
            expected['coin', 0] -= 30 + money
            row = letter(1, a.guid, subject, entry, money, cod)
            if entry:
                expected['bag', 0, guid, entry] -= 1
            if entry or money:
                due = time.time() + 3600
                self.pending[subject] = row, due
                if entry:
                    self.originals[entry] = guid
                if subject == 'parcel':
                    self.parcel_due = due + 3 * 86400
            else:
                expected[row] += 1
        return self.verify(before, expected) + (', in transit' if subject in self.pending else '')

    def save(self):
        state = self.read()
        path = self.players[0].args.report / 'economy.json'
        path.parent.mkdir(parents=True, exist_ok=True)
        data = dict(guids=[p.guid for p in self.players], state=list(state.items()),
                    mail=list(self.mail.items()), originals=self.originals, pending=self.pending,
                    expires=self.expires, parcel_due=self.parcel_due, fees=self.fees,
                    deposits=self.deposits, initial=self.initial)
        result = self.balance(state)
        path.write_text(json.dumps(data, indent=2))
        return result

    def balance(self, state):
        money, items = totals(state)
        transit = Counter(row for row, _ in self.pending.values())
        cash, count = totals(transit)
        held = sum(self.deposits[key[3]] * n for key, n in state.items() if key[0] == 'auction')
        detail = (f'{summary(state)}, transit {cash}c/{count} items, '
                  f'deposits {held}c, fees {self.fees}c')
        check((money + cash + held + self.fees, items + count) == self.initial,
              f'initial={self.initial}, {detail}')
        return detail

    def load(self, path):
        data = json.loads(Path(path).read_text())
        check(len(self.players) == len(data['guids']) == 3, 'three original Accounts required')
        for p, guid in zip(self.players, data['guids']):
            reconnect(p, guid)
            speed(p)
        self.initial = tuple(data['initial'])
        self.fees = data['fees']
        self.deposits = {int(k): v for k, v in data['deposits'].items()}
        self.originals = {int(k): v for k, v in data['originals'].items()}
        self.pending = {k: (tuple(row), due) for k, (row, due) in data['pending'].items()}
        self.expires = data['expires']
        self.parcel_due = data['parcel_due']
        self.auctions = listings(self.players, self.hall())
        self.saved = Counter({tuple(k): n for k, n in data['state']})
        self.saved_mail = {mid: tuple(row) for mid, row in data['mail']}
        return 'original three Character GUIDs in World'

    def reconcile(self):
        actual = self.read()
        expected = self.saved.copy()
        now = time.time()
        for subject, (row, due) in list(self.pending.items()):
            if now >= due:
                expected[row] += 1
                del self.pending[subject]
        if self.expires and now >= self.expires:
            listing = one((k for k in expected if k[0] == 'auction' and k[3] == EXPIRE), 'timed lot')
            expected[listing] -= 1
            expected[auction_mail(0, EXPIRE, 3)] += 1
            self.fees += self.deposits[EXPIRE]
            self.expires = None
        if self.parcel_due and now >= self.parcel_due:
            for row in list(expected):
                if row[0] == 'mail' and row[1] == 1 and row[4] in ('parcel', 'cod'):
                    expected[row] -= 1
                    if row[5]:
                        expected[letter(0, self.players[1].guid, row[4], row[5], flags=2)] += 1
            self.parcel_due = None
        compare(expected, actual)
        for mid, row in self.saved_mail.items():
            if expected[row]:
                check(self.mail.get(mid) == row, f'mail {mid} changed identity')
        return self.balance(actual)


def resume(walk, book, path):
    step = partial(walk.step, timeout=90)
    step('rejoin', 'same three Characters in Account order', lambda: book.load(path),
         assisted=True, timeout=120)
    step('reconcile', 'saved GUIDs, balances, listings and recipients plus due deliveries and returns',
         book.reconcile, needs=['rejoin'])
    if walk.results['reconcile'] != 'pass':
        return
    a, b, _ = book.players
    for subject, entry, money, cod in [('money', 0, 130, 0), ('gift', GIFT, 0, 0), ('cod', COD, 0, 250)]:
        row = letter(1, a.guid, subject, entry, money, cod)
        if row in book.mail.values():
            step('take_' + subject, f'collect {subject} once, charge {cod}c',
                 lambda row=row, entry=entry: mail_action(book, row, 2 if entry else 1,
                                                          book.originals.get(entry, 0)))
    payment = letter(0, b.guid, 'cod', money=250, flags=8)
    if payment in book.mail.values():
        step('payment', 'sender collects exactly 250c', lambda: mail_action(book, payment, 1))
    if auction_mail(0, EXPIRE, 3) in book.mail.values():
        step('expired_lot', 'seller collects unsold lot with no deposit refund',
             lambda: mail_action(book, auction_mail(0, EXPIRE, 3), 2))
        step('expired_guid', 'same unsold item GUID', lambda: identity(book, 0, EXPIRE), needs=['expired_lot'])
    returned = letter(0, b.guid, 'parcel', PARCEL, flags=2)
    if returned in book.mail.values():
        step('expired_mail', 'sender recovers original unclaimed COD item without payment',
             lambda: mail_action(book, returned, 2, book.originals[PARCEL]))
    step('checkpoint', 'record reconciled balances and recipients', book.save)


def run(walk):
    step = partial(walk.step, timeout=90)
    players = walk.clients[:3]
    book = Economy(players)
    path = os.getenv('WALK_ECONOMY_RESUME')
    if path:
        return resume(walk, book, path)

    def setup():
        check(len(players) == 3, 'three dedicated GM Accounts required')
        for p, entries in zip(players, [(TRADE, GIFT, COD, SALE, CANCEL, EXPIRE, PARCEL), (OTHER,), ()]):
            p.logon()
            p.create(race=3)
            p.enter()
            arrange(p, entries)
            speed(p)
        book.auctions = listings(players, book.hall())
        state = book.read()
        book.initial = totals(state)
        return book.balance(state)

    step('setup', 'three dwarves with funds and distinct items in Ironforge', setup,
         assisted=True, timeout=150)
    step('missing', 'error 4 and no debit', lambda: book.send('missing', missing=True), needs=['setup'])
    step('money', '130c sent plus 30c postage', lambda: book.send('money', money=130), needs=['setup'])
    step('gift', 'one item sent plus 30c postage', lambda: book.send('gift', GIFT), needs=['setup'])
    step('cod', 'one item sent COD 250c plus 30c postage', lambda: book.send('cod', COD, cod=250), needs=['setup'])
    step('parcel', '1c COD left for three-day expiry plus 30c postage',
         lambda: book.send('parcel', PARCEL, cod=1), needs=['setup'])
    step('letter', 'one letter for 30c', lambda: book.send('letter'), needs=['setup'])
    step('return', 'back to sender without more postage',
         lambda: mail_action(book, letter(1, players[0].guid, 'letter'), 3), needs=['letter'])
    step('cancel', 'both offers withdrawn', lambda: trade(book, 'cancel'), needs=['setup'])
    step('disconnect', 'one accept then socket close, neither offer moves',
         lambda: trade(book, 'disconnect'), needs=['setup'])
    step('complete', 'swap GUIDs and transfer net 25c', lambda: trade(book, 'complete'), needs=['setup'])
    step('list', 'one lot, 5% deposit', lambda: auction(book, SALE, 'list'), needs=['setup'])
    step('bid', 'second Character bids 100c', lambda: auction(book, SALE, 'bid', 1, 100),
         needs=['list'])
    step('outbid', 'third bids 105c, second receives 100c by mail',
         lambda: auction(book, SALE, 'bid', 2, 105), needs=['bid'])
    step('refund', 'second collects 100c once', lambda: mail_action(book, auction_mail(1, SALE, 0, 100), 1),
         needs=['outbid'])
    step('buyout', 'second wins for 500c, third refunded, seller gets sale less cut plus deposit',
         lambda: auction(book, SALE, 'bid', 1, 500), needs=['outbid'])
    step('won', 'winner collects one item, replay pays nothing', lambda: mail_action(book, auction_mail(1, SALE, 1), 2),
         needs=['buyout'])
    step('won_guid', 'winner has the original listed GUID',
         lambda: identity(book, 1, SALE), needs=['won'])
    step('relist', 'second lot, 5% deposit', lambda: auction(book, CANCEL, 'list'), needs=['setup'])
    step('rebid', 'third bids 100c', lambda: auction(book, CANCEL, 'bid', 2, 100),
         needs=['relist'])
    step('withdraw', '5c cut, deposit lost, refund and item returned by mail',
         lambda: auction(book, CANCEL, 'cancel'), needs=['rebid'])
    step('returned', 'seller collects cancelled item, replay pays nothing', lambda: mail_action(book, auction_mail(0, CANCEL, 5), 2),
         needs=['withdraw'])
    step('returned_guid', 'seller has the original cancelled GUID',
         lambda: identity(book, 0, CANCEL), needs=['returned'])
    step('timed', 'leave two-hour lot for expiry', lambda: auction(book, EXPIRE, 'list'),
         needs=['setup'])
    step('checkpoint', 'record balances and recipients', book.save, needs=['setup'])
