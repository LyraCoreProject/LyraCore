"""GameObject type breadth over World Source templates and build-5875 Golden Traces."""

from collections import defaultdict


KEY = 'gameobjects'
TITLE = 'GameObject types'
UNIT = 'template'
METHOD = (
    'Each gameobject_template entry counts once at its latest patch through 10. '
    'A GAMEOBJECT_STATE values update, successful loot response or duel request must name '
    'the object by GUID. Handling requires a type-specific Module path for gameplay or visibility.'
)

# GameObjectDefines.h, GameobjectTypes at vmangos d9173eca.
NAMES = {
    0: 'DOOR', 1: 'BUTTON', 2: 'QUESTGIVER', 3: 'CHEST', 4: 'BINDER', 5: 'GENERIC',
    6: 'TRAP', 7: 'CHAIR', 8: 'SPELL_FOCUS', 9: 'TEXT', 10: 'GOOBER', 11: 'TRANSPORT',
    12: 'AREADAMAGE', 13: 'CAMERA', 14: 'MAP_OBJECT', 15: 'MO_TRANSPORT',
    16: 'DUEL_ARBITER', 17: 'FISHINGNODE', 18: 'SUMMONING_RITUAL', 19: 'MAILBOX',
    20: 'AUCTIONHOUSE', 21: 'GUARDPOST', 22: 'SPELLCASTER', 23: 'MEETINGSTONE',
    24: 'FLAGSTAND', 25: 'FISHINGHOLE', 26: 'FLAGDROP', 27: 'MINI_GAME',
    28: 'LOTTERY_KIOSK', 29: 'CAPTURE_POINT', 30: 'AURA_GENERATOR',
}

HANDLED = {
    # gameobject::use_resolved_gameobject. Synthetic GATHER is a chest, never source type 25.
    0, 1, 3, 10, 13, 18, 24, 26,
    2,  # quest::gameobject_relations
    6,  # hunter_trap
    8,  # creatures::hostile_summon::spell_focus_near
    11, 15,  # native::visibility, transport
    16,  # duel, native::duel
    19,  # native::mail::at_mailbox
    23,  # meeting_stone
}

UPDATE_OBJECTS = (0x0A9, 0x1F6)
SMSG_LOOT_RESPONSE = 0x160
SMSG_DUEL_REQUESTED = 0x167


def evidence_guids(packet):
    fields = packet['fields']
    if packet['opcode'] in UPDATE_OBJECTS:
        for item in fields.get('objects', {}).get('value', []):
            obj = item['value']
            # UPDATETYPE_VALUES only. State 0 (active) is evidence too.
            if (obj['kind']['value'] == 0
                    and 'field_14' in obj.get('values', {}).get('value', {})):
                yield obj['guid']['value']
    elif packet['opcode'] == SMSG_LOOT_RESPONSE and fields.get('loot_type', {}).get('value'):
        yield fields['guid']['value']
    elif packet['opcode'] == SMSG_DUEL_REQUESTED and 'flag' in fields:
        yield fields['flag']['value']


def measure(connection, traces):
    types = dict(connection.execute('''
        SELECT entry, type FROM gameobject_template
        JOIN (SELECT entry, MAX(patch) AS patch FROM gameobject_template
              WHERE patch <= 10 GROUP BY entry) USING (entry, patch)
    '''))
    users = defaultdict(set)
    for entry, kind in types.items():
        users[kind].add(entry)

    covered = {}
    for trace in traces:
        if trace['header']['origin']['kind'] != 'golden':
            continue
        for packet in trace['packets']:
            for guid in evidence_guids(packet):
                # vmangos HIGHGUID_GAMEOBJECT and HIGHGUID_TRANSPORT carry a 24-bit entry.
                if guid >> 48 not in (0xF110, 0xF120):
                    continue
                entry = (guid >> 24) & 0xFFFFFF
                kind = types.get(entry)
                if kind is None or (packet['opcode'] == SMSG_DUEL_REQUESTED and kind != 16):
                    continue
                example = (trace['header']['scenario'], entry)
                covered[kind] = min(example, covered.get(kind, example))

    names = {kind: NAMES.get(kind, 'unknown') for kind in users}
    return dict(users), covered, HANDLED & users.keys(), names
