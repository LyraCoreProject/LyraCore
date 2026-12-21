"""Build 5875 client views. Field indices follow codec/update_mask.rs."""

from struct import unpack_from

from headless import packed_guid

OPCODES = {
    0x3a: 'CHAR_CREATE', 0x3b: 'CHAR_ENUM', 0x41: 'CHARACTER_LOGIN_FAILED',
    0x4c: 'LOGOUT_RESPONSE', 0x4d: 'LOGOUT_COMPLETE', 0x58: 'ITEM_QUERY_SINGLE_RESPONSE',
    0x5d: 'QUEST_QUERY_RESPONSE', 0x96: 'MESSAGECHAT', 0xa9: 'UPDATE_OBJECT', 0xaa: 'DESTROY_OBJECT',
    0xdd: 'MONSTER_MOVE', 0xfa: 'TRIGGER_CINEMATIC', 0x112: 'INVENTORY_CHANGE_FAILURE', 0x122: 'INITIALIZE_FACTIONS',
    0x124: 'SET_FACTION_STANDING', 0x129: 'ACTION_BUTTONS', 0x143: 'ATTACKSTART',
    0x144: 'ATTACKSTOP', 0x145: 'ATTACKSWING_NOTINRANGE', 0x146: 'ATTACKSWING_BADFACING',
    0x147: 'ATTACKSWING_NOTSTANDING', 0x148: 'ATTACKSWING_DEADTARGET',
    0x149: 'ATTACKSWING_CANT_ATTACK', 0x14a: 'ATTACKERSTATEUPDATE', 0x160: 'LOOT_RESPONSE', 0x161: 'LOOT_RELEASE_RESPONSE',
    0x162: 'LOOT_REMOVED', 0x163: 'LOOT_MONEY_NOTIFY', 0x165: 'LOOT_CLEAR_MONEY',
    0x166: 'ITEM_PUSH_RESULT', 0x17d: 'GOSSIP_MESSAGE', 0x17e: 'GOSSIP_COMPLETE',
    0x183: 'QUESTGIVER_STATUS', 0x185: 'QUESTGIVER_QUEST_LIST', 0x188: 'QUESTGIVER_QUEST_DETAILS',
    0x18b: 'QUESTGIVER_REQUEST_ITEMS', 0x18d: 'QUESTGIVER_OFFER_REWARD',
    0x18f: 'QUESTGIVER_QUEST_INVALID', 0x191: 'QUESTGIVER_QUEST_COMPLETE',
    0x192: 'QUESTGIVER_QUEST_FAILED', 0x196: 'QUESTUPDATE_FAILED', 0x198: 'QUESTUPDATE_COMPLETE',
    0x199: 'QUESTUPDATE_ADD_KILL', 0x19f: 'LIST_INVENTORY', 0x1a1: 'SELL_ITEM',
    0x1a5: 'BUY_FAILED', 0x1d0: 'LOG_XPGAIN', 0x1d4: 'LEVELUP_INFO',
    0x1fc: 'ENVIRONMENTAL_DAMAGE_LOG', 0x1dd: 'PONG', 0x1ee: 'AUTH_RESPONSE', 0x236: 'LOGIN_VERIFY_WORLD',
}


def opcode(number):
    return 'SMSG_' + OPCODES[number] if number in OPCODES else hex(number)


def u32(body, offset=0):
    return unpack_from('<I', body, offset)[0]


def listed_realms(body):
    offset = 5
    for _ in range(body[4]):
        flags = body[offset + 4]
        start = body.index(0, offset + 5) + 1
        end = body.index(0, start)
        yield body[start:end].decode(), flags
        offset = end + 8  # CString terminator, population, character count, category and ID.


def characters(body):
    offset = 1
    for _ in range(body[0]):
        guid, = unpack_from('<Q', body, offset)
        end = body.index(0, offset + 8)
        name = body[offset + 8:end].decode()
        offset = end + 1
        race, job, level, area, world, *point = unpack_from('<BB6xBIIfff', body, offset)
        yield name, (guid, race, job, level, area, world, tuple(point))
        offset += 150


def movement(body, offset):
    flags = body[offset]
    offset += 1
    point = None
    if flags & 0x20:
        move = u32(body, offset)
        point = unpack_from('<fff', body, offset + 8)
        offset += 52  # MovementInfo and six speeds
        for bit, size in ((0x2000000, 24), (0x200000, 4), (0x2000, 16), (0x4000000, 4)):
            if move & bit:
                offset += size
        if move & 0x400000:
            offset += 4 if u32(body, offset) & 0x40000 else 0
            offset += 20 + 12 * (1 + u32(body, offset + 16))
    elif flags & 0x40:
        point = unpack_from('<fff', body, offset)
        offset += 16
    if flags & 0x10:
        offset += 4
    if flags & 4:
        offset += 1 + body[offset].bit_count()
    if flags & 2:
        offset += 4
    return point, offset


def updates(body):
    offset = 5
    for _ in range(u32(body)):
        kind = body[offset]
        offset += 1
        if kind == 4:
            count = u32(body, offset)
            offset += 4
            for _ in range(count):
                yield packed_guid(body[offset:]), None, None, None
                offset += 1 + body[offset].bit_count()
            continue
        guid = packed_guid(body[offset:])
        offset += 1 + body[offset].bit_count()
        object_type = point = None
        if kind in (2, 3):
            object_type = body[offset]
            point, offset = movement(body, offset + 1)
        elif kind != 0:
            raise ValueError(f'unknown object update {kind}')
        end = offset + 1 + body[offset] * 4
        mask = int.from_bytes(body[offset + 1:end], 'little')
        offset = end
        fields = {}
        while mask:
            fields[(mask & -mask).bit_length() - 1] = u32(body, offset)
            mask &= mask - 1
            offset += 4
        yield guid, object_type, point, fields
    if offset != len(body):
        raise ValueError(f'consumed {offset} of {len(body)} update bytes')
