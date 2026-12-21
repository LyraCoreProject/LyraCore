import math
from struct import pack

from walk_client import check


def run(walk):
    p = walk.player
    step = walk.step
    saved = {}

    def enter():
        result = p.enter()
        check(p.map == 0 and math.dist(p.point, (-8949.95, -132.49, 83.53)) < 10, result)
        saved.update(point=p.point, progress=(p.me[34], p.me.get(716, 0)), buttons=p.buttons)
        return result

    def query():
        entry = next(i for i in (159, 2512, 2901, 117)
                     if all(f.get(3) != i for f in p.fields.values()))
        reply = p.request(0x56, pack('<IQ', entry, 0), 0x58)
        check(reply.startswith(pack('<I', entry)) and len(reply) > 12 and reply[12],
              f'item requested={entry} reply={reply[:12].hex()}')
        return f'SMSG_ITEM_QUERY_SINGLE_RESPONSE entry={entry} name={reply[12:].split(bytes(1))[0].decode()}'

    def set_action():
        buttons = list(p.buttons)
        buttons[119] = 0x40000000 if buttons[119] != 0x40000000 else 0x40000001
        p.send(0x128, pack('<BI', 119, buttons[119]))
        p.collect()
        saved['buttons'] = tuple(buttons)
        return 'CMSG_SET_ACTION_BUTTON slot=119 fenced by SMSG_PONG'

    def wrong_account():
        check(len(walk.clients) > 1, 'second account required')
        other = walk.clients[1]
        other.logon()
        check(p.name not in other.roster(), 'foreign character in SMSG_CHAR_ENUM')
        other.send(0x3d, pack('<Q', p.guid))
        packets = other.collect()
        check((0x41, b'\x01') in packets and not other.packets(0x236),
              'expected explicit login refusal without World entry')
        return 'SMSG_CHARACTER_LOGIN_FAILED reason=1'

    def reconnect():
        p.logon()
        identity = p.roster().get(p.name)
        check(identity and identity[:4] == p.identity[:4], 'name, GUID, race, class or level changed')
        # A new character reports zone zero until its first World Session.
        area, world, point = identity[4:]
        check(area in (9, 12) and world == 0 and math.dist(point, saved['point']) < 0.1,
              f'roster area={area} map={world} xyz={point}')
        p.enter()
        check(p.map == world and math.dist(p.point, point) < 0.1, f'map={p.map} xyz={p.point}')
        check(saved['progress'] == (p.me[34], p.me.get(716, 0)), 'level or XP changed')
        return f'SMSG_CHAR_ENUM same character, area={area}, map=0, position and XP retained'

    def bars():
        changed = [i for i, value in enumerate(saved['buttons']) if p.buttons[i] != value]
        check(not changed, f'changed slots={changed} slot 119={p.buttons[119]:#x}')
        return f'SMSG_ACTION_BUTTONS slot 119={p.buttons[119]:#x}, other 119 unchanged'

    step('list', 'Realm listed and authenticated', p.logon)
    step('create', 'new human warrior in roster', p.create, needs=['list'])
    step('enter', 'self in Northshire', enter, needs=['create'])
    step('query', 'unseen item has a name', query, needs=['enter'])
    step('set_action', 'send macro in slot 119 before logout', set_action, needs=['enter'])
    step('logout', 'logout completes', p.logout, needs=['enter'], timeout=40)
    step('ownership', 'second account refused while owner offline', wrong_account, needs=['logout'])
    step('reconnect', 'identity, area, position and progress persist', reconnect, needs=['logout'])
    step('buttons', 'all 120 slots match including new macro', bars, needs=['set_action', 'reconnect'])
