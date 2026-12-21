"""Two Night Elves in Shadowglen. Supply ten Accounts, the fourth with GM permission."""

from struct import pack, unpack_from
import time

from walk_client import check
from walk_wire import u32

BALANCE, ILTHALAINE, BOAR = 456, 2079, 1984


def name(p):
    return p.name.encode() + b'\0'


def create(p, race=4):
    p.logon()
    p.create(race)


def collect(*players):
    for p in players:
        p.collect()


def private(observer, *opcodes):
    observer.collect()
    leaked = [hex(op) for op, _ in observer.events if op in opcodes]
    check(not leaked, f'outsider received {leaked}')


def send_chat(p, kind, message, target=b''):
    p.send(0x95, pack('<II', kind, 7) + target + message)
    p.collect()


def chat(sender, recipients, outsider, kind, text, target=b''):
    message = text.encode() + b' ' + name(sender)
    send_chat(sender, kind, message, target)
    collect(*recipients, outsider)
    for p in [outsider, *recipients, sender]:
        lines = [b for b in p.packets(0x96) if message in b]
        expected = [] if p == outsider else [7 if kind == 6 and p == sender else kind]
        check([b[0] for b in lines] == expected,
              f'{"outsider" if p == outsider else "participant"} chat types={[b[0] for b in lines]}')
        for line in lines:
            speaker = recipients[0] if line[0] == 7 else sender
            check(pack('<Q', speaker.guid) in line and target in line if kind == 14
                  else unpack_from('<Q', line, 5)[0] == speaker.guid, 'wrong channel or speaker')
    return f'chat type={kind}, sender and {len(recipients)} recipients once, outsider silent'


def social(walk, a, b, observer, far, enemy):
    def offline():
        send_chat(a, 6, b'Anyone there?\0', name(b))
        check(name(b) in a.packets(0x2a9), 'missing player-not-found reply')
        return 'SMSG_CHAT_PLAYER_NOT_FOUND for offline player'

    def friend():
        a.send(0x69, name(b))
        a.collect()
        check(pack('<BQ', 7, b.guid) in a.packets(0x68), 'missing offline friend')
        return 'FRIEND_ADDED_OFFLINE'

    def online():
        a.collect()
        check(any(body.startswith(pack('<BQB', 2, b.guid, 1)) for body in a.packets(0x68)),
              'missing online notice')
        return 'FRIEND_ONLINE for new friend'

    def faction():
        send_chat(a, 6, b'Across factions\0', name(enemy))
        enemy.collect()
        check(b'' in a.packets(0x219) and not any(b'Across factions' in line for line in enemy.packets(0x96)),
              'missing wrong-faction reply or whisper delivered')
        return 'SMSG_CHAT_WRONG_FACTION, no delivery'

    channel = b'Shadow ' + name(a).lower()

    def join():
        for p in (a, b):
            p.send(0x97, channel + b'\0')
            p.collect()
            check(any(line.startswith(b'\2' + channel) for line in p.packets(0x99)), 'join not confirmed')
        private(observer, 0x99)
        return 'two join notices, none outside'

    def ignore():
        b.send(0x6c, name(a))
        b.collect()
        check(pack('<BQ', 15, a.guid) in b.packets(0x68), 'missing ignore confirmation')
        return 'FRIEND_IGNORE_ADDED'

    def ignored_whisper():
        send_chat(a, 6, b'On ignore\0', name(b))
        b.collect()
        # Build 5875 filters whispers at the recipient and returns CMSG_CHAT_IGNORED.
        lines = [line for line in b.packets(0x96) if b'On ignore' in line]
        check(len(lines) == 1 and lines[0][0] == 6 and unpack_from('<Q', lines[0], 5)[0] == a.guid,
              f'whispers to filter={len(lines)}')
        b.send(0x225, pack('<Q', a.guid))
        collect(b, a)
        check(any(line[0] == 22 and unpack_from('<Q', line, 5)[0] == b.guid for line in a.packets(0x96)),
              'missing CHAT_MSG_IGNORED')
        return 'one whisper filtered by client, sender notified'

    def ignored_invite():
        a.send(0x6e, name(b))
        collect(a, b)
        check(bytes(4) + name(b) + pack('<I', 8) in a.packets(0x7f) and not b.packets(0x6f),
              f'party results={a.packets(0x7f)}, invites={len(b.packets(0x6f))}')
        return 'IGNORING_YOU, no invite'

    def unignore():
        b.send(0x6d, pack('<Q', a.guid))
        b.collect()
        check(pack('<BQ', 16, a.guid) in b.packets(0x68), 'missing ignore removal')
        return 'FRIEND_IGNORE_REMOVED'

    step = walk.step
    step('offline', 'offline whisper refused', offline, needs=['create'])
    step('friend', 'add offline friend', friend, needs=['create'])
    step('enter', 'friend enters Shadowglen', b.enter, needs=['create'])
    step('online', 'receive online notice', online, needs=['friend', 'enter'])
    step('say', 'nearby only', lambda: chat(a, [b, observer], far, 0, 'Hello'), needs=['enter'])
    step('yell', 'nearby only', lambda: chat(a, [b, observer], far, 5, 'Over here'), needs=['enter'])
    step('whisper', 'whisper and sender echo only',
         lambda: chat(a, [b], observer, 6, 'Psst', name(b)), needs=['enter'])
    step('enemy', 'opposite faction refused', faction, needs=['horde'])
    step('logout', 'free session for ninth signer', enemy.logout, needs=['horde'], timeout=45)
    step('join', 'join custom channel', join, needs=['enter'])
    step('channel', 'channel members only',
         lambda: chat(a, [b], observer, 14, 'Channel', channel), needs=['join'])
    step('ignore', 'ignore inviter', ignore, needs=['enter'])
    step('ignored_whisper', 'suppress whisper and notify sender', ignored_whisper, needs=['ignore'])
    step('ignored_invite', 'reject ignored invite', ignored_invite, needs=['ignore'])
    step('unignore', 'remove ignore', unignore, needs=['enter'])


def invite(a, b, observer, accept):
    a.send(0x6e, name(b))
    collect(a, b)
    check(name(a) in b.packets(0x6f), f'no invitation, results={a.packets(0x7f)}')
    b.send(0x72 if accept else 0x73)
    collect(b, a)
    private(observer, 0x6f, 0x74, 0x7d)
    if not accept:
        check(name(b) in a.packets(0x74) and not a.packets(0x7d) and not b.packets(0x7d),
              'decline absent or group formed')
        return 'SMSG_GROUP_DECLINE, no roster'
    for player, other in ((a, b), (b, a)):
        roster = player.packets(0x7d)[-1]
        check(u32(roster, 2) == 1 and roster[6:-19] == name(other) + pack('<QBB', other.guid, 1, 0)
              and unpack_from('<Q', roster, len(roster)-19)[0] == a.guid, 'wrong membership or leader')
    return 'both rosters show the other member and same leader'


def share(a, b, observer):
    b.move(a.point)
    a.send(0x19d, pack('<I', BALANCE))
    collect(a, b)
    pair = pack('<QI', a.guid, BALANCE)
    check(any(body.startswith(pair) for body in b.packets(0x188)), f'no details, results={a.packets(0x276)}')
    b.send(0x189, pair)
    collect(b, a)
    private(observer, 0x188, 0x276)
    check(b.quest_slot(BALANCE) is not None and pack('<QB', b.guid, 2) in a.packets(0x276),
          f'log slot={b.quest_slot(BALANCE)}, results={a.packets(0x276)}')
    return 'quest 456 in both logs, sharer received ACCEPT_QUEST'


def approach(p, entry):
    p.collect()
    while not (guid := p.nearest(entry)):
        time.sleep(1)
        p.collect()
    p.approach(guid)
    return guid


def run(walk):
    step = walk.step
    if len(walk.clients) < 10:
        step('accounts', 'ten accounts', lambda: check(False, 'need ten accounts, fourth with GM permission'))
        return
    a, b, observer, founder, far, *others = walk.clients[:10]
    enemy = others[-1]

    def create_players():
        for p in (a, b, observer, far):
            create(p, 3 if p == far else 4)
            if p != b:
                p.enter()
        return 'two in Shadowglen, one in Coldridge, friend offline'

    def horde():
        create(enemy, 2)
        return enemy.enter()

    step('create', 'near and distant observers', create_players, timeout=60)
    step('horde', 'opposite-faction player online', horde, needs=['create'])
    social(walk, a, b, observer, far, enemy)
    step('decline', 'decline without forming a party', lambda: invite(a, b, observer, False), needs=['enter'])
    step('accept', 'accept a fresh invite', lambda: invite(a, b, observer, True), needs=['enter'])
    step('party', 'party chat stays private', lambda: chat(a, [b], observer, 1, 'Party'), needs=['accept'])
    step('quest', 'accept The Balance of Nature', lambda: a.accept(approach(a, ILTHALAINE), BALANCE),
         needs=['enter'], timeout=90)
    step('share', 'share and accept quest 456', lambda: share(a, b, observer), needs=['accept', 'quest'])
    combat(walk, a, b, observer)
    leave_party(walk, a, b, observer, far)
    guild(walk, founder, [a, b, observer, far, *others])
    meeting_stone(walk, founder, observer)


def kill(a, b):
    guid = approach(a, BOAR)
    b.collect()
    b.approach(guid)
    a.collect()
    a.approach(guid)
    b.target(guid)
    b.send(0x141, pack('<Q', guid))
    a.attack_until_dead(guid)
    b.collect()
    check(pack('<QQ', b.guid, guid) in b.packets(0x143), 'second player did not attack')
    return guid


def combat(walk, a, b, observer):
    players = (a, b)
    rolls = []

    def method():
        a.send(0x7a, pack('<IQI', 3, 0, 0))
        collect(a, b)
        for p in players:
            check(any(roster.endswith(pack('<BQBB', 3, 0, 0, 0)) for roster in p.packets(0x7d)),
                  'missing group loot update')
        private(observer, 0x7d)
        return 'both rosters show Group Loot, poor threshold'

    def fight():
        before = [p.me.get(716, 0) for p in players]
        guid = kill(a, b)
        rolls.extend(both_rolls(guid))
        gains = []
        for p, xp in zip(players, before):
            change = p.me.get(716, 0) - xp
            logs = [u32(line, 8) for line in p.packets(0x1d0) if line.startswith(pack('<Q', guid))]
            slot = p.quest_slot(BALANCE)
            count = (p.me.get(199 + slot*3, 0) >> 6) & 63 if slot is not None else None
            credits = [unpack_from('<IIIIQ', line) for line in p.packets(0x199) if u32(line) == BALANCE]
            check(count == 1 and credits == [(BALANCE, BOAR, 1, 4, guid)] and logs == [change] and change > 0,
                  f'player {len(gains)+1} count={count}, credits={credits}, XP +{change}, logs={logs}')
            gains.append(change)
        private(observer, 0x199, 0x1d0, 0x2a1)
        return f'one boar, both 1/4, XP gains={gains}'

    def both_rolls(guid):
        starts = [[line[:16] for line in p.packets(0x2a1) if line.startswith(pack('<Q', guid))]
                  for p in players]
        check(starts[0] == starts[1], 'different loot rolls')
        return starts[0]

    def roll():
        for _ in range(6):
            if rolls:
                break
            rolls.extend(both_rolls(kill(a, b)))
        check(rolls, 'no roll after seven kills')
        for key in rolls:
            entry = u32(key, 12)
            before = [p.count(entry) for p in players]
            for p, vote in zip(players, [1, 2]):
                p.send(0x2a0, key[:12] + bytes([vote]))
                p.collect()
            for p in players:
                p.collect()
                wins = [line for line in p.packets(0x29f) if line.startswith(key)]
                check(len(wins) == 1 and wins[0][24:32] == pack('<Q', a.guid) and wins[0][-1] == 1,
                      f'entry={entry}, wins={wins}')
            check(a.count(entry) > before[0] and b.count(entry) == before[1], 'wrong inventory after roll')
        private(observer, 0x2a1, 0x2a2, 0x29f)
        return f'Need beat Greed, winner received items={[u32(k, 12) for k in rolls]}'

    walk.step('method', 'roll on any quality', method, needs=['accept'])
    walk.step('fight', 'one credit and XP each', fight, needs=['share'], timeout=120)
    walk.step('roll', 'Need wins over Greed', roll, needs=['method'], timeout=240)


def leave_party(walk, a, b, observer, far):
    def leader():
        a.send(0x78, pack('<Q', b.guid))
        collect(a, b)
        for p in (a, b):
            check(name(b) in p.packets(0x79) and p.packets(0x7d)[-1][-19:-11] == pack('<Q', b.guid),
                  'leadership did not transfer')
        private(observer, 0x79, 0x7d)
        return 'both see new leader'

    def third():
        b.send(0x6e, name(far))
        collect(b, far)
        check(name(b) in far.packets(0x6f), 'new leader could not invite')
        far.send(0x72)
        collect(far, b, a)
        check(all(u32(p.packets(0x7d)[-1], 2) == 2 for p in (a, b, far)), 'wrong party size')
        private(observer, 0x6f, 0x7d)
        return 'three members'

    def kick():
        b.send(0x76, pack('<Q', far.guid))
        collect(b, far, a)
        check(b'' in far.packets(0x77) and bytes(14) in far.packets(0x7d), 'missing kick notice')
        check(all(u32(p.packets(0x7d)[-1], 2) == 1 and pack('<Q', far.guid) not in p.packets(0x7d)[-1]
                  for p in (a, b)), 'kicked member still in roster')
        private(observer, 0x77, 0x7d)
        return 'kick notice, two members remain'

    def leave():
        a.send(0x7b)
        collect(a, b)
        check(all(bytes(14) in p.packets(0x7d) for p in (a, b)) and not a.packets(0x77),
              'missing empty roster or unexpected kick')
        private(observer, 0x77, 0x7d)
        return 'both rosters cleared'

    walk.step('leader', 'transfer leadership', leader, needs=['accept'])
    walk.step('third', 'new leader invites third member', third, needs=['leader'])
    walk.step('kick', 'leader removes member', kick, needs=['third'])
    walk.step('leave', 'voluntary exit', leave, needs=['kick'])


def teleport(p, destination):
    p.chat('.tele ' + destination)
    moves = p.packets(0xc7)
    check(moves, f'no teleport to {destination}, check GM permission')
    body = moves[-1]
    p.point = unpack_from('<fff', body, 13 + body[0].bit_count())


def guild(walk, owner, signers):
    a, b, observer, far, *extras = signers
    step = walk.step

    def prepare():
        create(owner, 1)
        owner.enter()
        owner.chat('.money 1000')
        check(owner.me.get(1176) == 1000, 'need GM permission on fourth account')
        teleport(owner, 'stormwind')
        owner.move((-8900, 605, 95))
        return '1000 copper in Stormwind'

    def buy():
        vendor = approach(owner, 4974)
        listing = owner.request(0x1bb, pack('<Q', vendor), 0x1bc, pack('<Q', vendor))
        check(u32(listing, 13) == 5863 and u32(listing, 21) == 1000, 'unexpected charter or price')
        owner.send(0x1bd, pack('<QIQ', vendor, 0, 0) + b'Walkers of ' + name(owner) + bytes(51))
        owner.collect()
        check(owner.count(5863) == 1 and not owner.me.get(1176),
              f'charters={owner.count(5863)}, copper={owner.me.get(1176)}, replies={owner.packets(0x93)}')
        return 'one Guild Charter for 1000 copper'

    def gather():
        for p in extras:
            create(p)
            p.enter()
        return 'nine Alliance signers online'

    def charter():
        return next(g for g in owner.bags().values() if owner.fields[g][3] == 5863)

    def short():
        item = charter()
        owner.send(0x1c4, pack('<Q', item))
        owner.collect()
        check(pack('<I', 4) in owner.packets(0x1c5) and charter() == item, 'unsigned charter not refused')
        return 'insufficient signatures, charter retained'

    def sign():
        item = charter()
        petition = owner.fields[item][22]
        for count, signer in enumerate(signers):
            owner.send(0x1c3, pack('<QQ', item, signer.guid))
            collect(owner, signer)
            prefix = pack('<QQIB', item, owner.guid, petition, count)
            check(any(line.startswith(prefix) for line in signer.packets(0x1bf)), f'offer {count+1} absent')
            signer.send(0x1c0, pack('<QB', item, 0))
            collect(signer, owner)
            result = pack('<QQI', item, signer.guid, 0)
            check(all(result in p.packets(0x1c1) for p in (signer, owner)),
                  f'signature {count+1} results={signer.packets(0x1c1)}')
        body = owner.request(0x1be, pack('<Q', item), 0x1bf, pack('<QQI', item, owner.guid, petition))
        check(body[20] == 9 and {unpack_from('<Q', body, 21+i*12)[0] for i in range(9)} ==
              {p.guid for p in signers}, f'signature count={body[20]} or signer mismatch')
        return 'nine offers, both sides confirmed each signature, list matches'

    def turn_in():
        item = charter()
        owner.send(0x1c4, pack('<Q', item))
        collect(owner, *signers)
        check(owner.packets(0x1c5) == [bytes(4)] and item not in owner.bags().values(),
              f'turn-in results={owner.packets(0x1c5)}')
        guild_id = owner.me.get(191)
        check(guild_id and not owner.me.get(192) and all(
            p.me.get(191) == guild_id and p.me.get(192) == 4 for p in signers), 'guild ID or rank mismatch')
        return 'charter consumed, one guild master and nine initiates'

    def leave():
        observer.send(0x8d)
        collect(observer, owner)
        check(not observer.me.get(191) and any(line[0] == 4 and name(observer) in line
                                               for line in owner.packets(0x92)), 'member did not leave')
        return 'one signer left, now an outsider'

    def denied(op, target):
        a.send(op, name(target))
        collect(a, target)
        check(pack('<IBI', 1, 0, 8) in a.packets(0x93) and not target.packets(0x83)
              and target.me.get(191, 0) == (0 if op == 0x82 else owner.me[191]),
              f'results={a.packets(0x93)}, invites={len(target.packets(0x83))}')
        return 'permission denied, membership unchanged'

    members = [p for p in signers if p != observer]

    def motd():
        text = b'Welcome ' + name(owner)
        owner.send(0x91, text)
        collect(owner, *members)
        private(observer, 0x92)
        check(all(p.packets(0x92).count(b'\2\1' + text) == 1 for p in [owner, *members]), 'missing MOTD')
        return 'nine members received MOTD once, former member silent'

    step('prepare', 'fund founder and reach Stormwind', prepare, assisted=True, timeout=100)
    step('charter', 'buy charter at listed price', buy, needs=['prepare'], timeout=90)
    step('unsigned', 'reject premature turn-in', short, needs=['charter'])
    step('signers', 'nine distinct signers', gather, needs=['enter', 'logout'], timeout=90)
    step('sign', 'offer and sign nine times', sign, needs=['charter', 'signers'], timeout=90)
    step('found', 'form guild and check ranks', turn_in, needs=['sign'])
    step('resign', 'member leaves guild', leave, needs=['found'])
    step('invite_right', 'initiate cannot invite outsider', lambda: denied(0x82, observer), needs=['resign'])
    step('kick_right', 'initiate cannot kick member', lambda: denied(0x8e, b), needs=['found'])
    step('motd', 'MOTD stays in guild', motd, needs=['resign'])
    step('guild_chat', 'guild chat stays in guild',
         lambda: chat(owner, members, observer, 3, 'Guild'), needs=['resign'])


def meeting_stone(walk, p, observer):
    def info():
        reply = p.request(0x296, b'', 0x295)
        check(reply == pack('<IB', 0, 5), f'queue={reply.hex()}')
        return 'no active party queue'

    def travel():
        p.chat('.level 20')
        p.chat('.god on')
        teleport(p, 'westfall_coast')
        p.move((-11089, 1561, 49.44))
        check(p.me[34] == 20 and stone(), 'level or Deadmines stone missing')
        return 'level 20 at Deadmines meeting stone'

    def stone():
        return next((g for g, kind in p.types.items() if kind == 5 and p.fields[g].get(21) == 23
                     and p.fields[g].get(3) == 178834), None)

    def queue(join):
        if join:
            p.send(0x292, pack('<Q', stone()))
        else:
            p.send(0x293)
        p.collect()
        expected = pack('<IB', 1581, 1) if join else bytes(5)
        check(expected in p.packets(0x295), f'queue={p.packets(0x295)}')
        private(observer, 0x295)
        return 'queued for area 1581' if join else 'queue cleared'

    walk.step('lfg_info', 'check queue status', info, needs=['prepare'])
    walk.step('stone', 'reach Deadmines', travel, needs=['prepare'], assisted=True, timeout=110)
    walk.step('lfg_join', 'join through meeting stone', lambda: queue(True), needs=['stone'])
    walk.step('lfg_leave', 'leave queue', lambda: queue(False), needs=['lfg_join'])
