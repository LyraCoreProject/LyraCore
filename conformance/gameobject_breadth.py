"""GameObject type breadth over World Source templates and build-5875 Golden Traces."""

from collections import defaultdict
from math import dist


KEY = 'gameobjects'
TITLE = 'GameObject types'
UNIT = 'template'
METHOD = (
    'Each gameobject_template entry counts once at its latest patch through 10. '
    'A GAMEOBJECT_STATE values update, successful loot response or duel request must name '
    'the object by GUID. A quest offer must name the giver. A spell hit must be followed by despawn and destruction of that object in the same step. '
    'For a single actor, the first interaction can also prove use of a unique nearby required '
    'spell focus or a one-seat chair at the teleport destination with matching sit state. '
    'Handling requires a type-specific Module path for gameplay or visibility.'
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
    # gameobject::use_resolved_gameobject. Type 25 here is the source fishing hole.
    0, 1, 3, 5, 7, 9, 10, 13, 17, 18, 20, 22, 24, 25, 26, 29,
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
SMSG_SPELL_GO = 0x132
SMSG_QUESTGIVER_QUEST_DETAILS = 0x188


def evidence_guids(packet):
    fields = packet['fields']
    if packet['opcode'] in UPDATE_OBJECTS:
        for item in fields.get('objects', {}).get('value', []):
            obj = item['value']
            # UPDATETYPE_VALUES only. State 0 (active) is evidence too.
            if (obj['kind']['value'] == 0
                    and 'field_14' in obj.get('values', {}).get('value', {})):
                yield obj['guid']['value']
    elif packet['opcode'] == SMSG_QUESTGIVER_QUEST_DETAILS and fields.get('entry', {}).get('value'):
        yield fields['guid']['value']
    elif packet['opcode'] == SMSG_LOOT_RESPONSE and fields.get('loot_type', {}).get('value'):
        yield fields['guid']['value']
    elif packet['opcode'] == SMSG_DUEL_REQUESTED and 'flag' in fields:
        yield fields['flag']['value']


def destroyed_hits(packets):
    hits, despawns = set(), set()
    for packet in packets:
        fields = packet['fields']
        step = packet.get('checkpoint')
        if step == 'opening':
            continue
        if packet['opcode'] == SMSG_SPELL_GO:
            hits.update((step, hit['value']) for hit in fields.get('hits', {}).get('value', []))
        elif packet['opcode'] == 0x0215:
            key = (step, fields.get('guid', {}).get('value'))
            if key in hits:
                despawns.add(key)
        elif packet['opcode'] == 0x00AA:
            guid = fields.get('guid', {}).get('value')
            if (step, guid) in despawns:
                yield guid


def position(fields):
    point = fields.get('position', {}).get('value', {})
    if all(axis in point for axis in 'xyz'):
        return tuple(point[axis]['value'] for axis in 'xyz')
    return None


def spatial_evidence(trace, templates, focuses):
    """Use opening positions only for the first checkpoint, before any other step can move us."""
    actor = trace['header'].get('character_guid')
    if not actor or trace['header'].get('characters'):
        return
    locations = {}
    step = None
    destination = state = None
    for packet in trace['packets']:
        fields = packet['fields']
        opcode = packet['opcode']
        if packet['checkpoint'] == 'opening':
            if opcode in UPDATE_OBJECTS:
                for block in fields.get('objects', {}).get('value', []):
                    obj = block['value']
                    if obj['kind']['value'] in (2, 3):
                        point = position(obj.get('movement', {}).get('value', {}))
                        if point:
                            locations[obj['guid']['value']] = point
            continue
        if step is None:
            step = packet['checkpoint']
        if step != packet['checkpoint']:
            break
        if opcode == 0x00C7 and fields.get('guid', {}).get('value') == actor:
            destination = position(fields)
        elif opcode == 0x029D:
            state = fields.get('state', {}).get('value')
        elif opcode == SMSG_SPELL_GO and fields.get('caster', {}).get('value') == actor:
            focus = focuses.get(fields.get('spell', {}).get('value'))
            if focus and actor in locations and destination is None:
                matches = [guid for guid, point in locations.items()
                           if guid >> 48 == 0xF110
                           and (data := templates.get((guid >> 24) & 0xFFFFFF))
                           and data[:2] == (8, focus) and dist(locations[actor], point) <= data[2]]
                if len(matches) == 1:
                    yield matches[0]
    if destination and state in (4, 5, 6):
        matches = [guid for guid, point in locations.items()
                   if guid >> 48 == 0xF110 and dist(destination, point) < 0.01
                   and templates.get((guid >> 24) & 0xFFFFFF) == (7, 1, state - 4)]
        if len(matches) == 1:
            yield matches[0]


def measure(connection, traces):
    templates = {entry: (kind, data0, data1) for entry, kind, data0, data1 in connection.execute('''
        SELECT entry, type, data0, data1 FROM gameobject_template
        JOIN (SELECT entry, MAX(patch) AS patch FROM gameobject_template
              WHERE patch <= 10 GROUP BY entry) USING (entry, patch)
    ''')}
    types = {entry: data[0] for entry, data in templates.items()}
    focuses = dict(connection.execute('''
        SELECT entry, requiresSpellFocus FROM spell_template
        JOIN (SELECT entry, MAX(build) AS build FROM spell_template
              WHERE build <= 5875 GROUP BY entry) USING (entry, build)
        WHERE requiresSpellFocus > 0
    '''))
    users = defaultdict(set)
    for entry, kind in types.items():
        users[kind].add(entry)

    covered = {}
    for trace in traces:
        if trace['header']['origin']['kind'] != 'golden':
            continue
        scenario = trace['header']['scenario']
        for guid in (*spatial_evidence(trace, templates, focuses), *destroyed_hits(trace['packets'])):
            entry = (guid >> 24) & 0xFFFFFF
            if guid >> 48 == 0xF110 and entry in types:
                kind = types[entry]
                covered[kind] = min((scenario, entry), covered.get(kind, (scenario, entry)))
        for packet in trace['packets']:
            for guid in evidence_guids(packet):
                # vmangos HIGHGUID_GAMEOBJECT and HIGHGUID_TRANSPORT carry a 24-bit entry.
                if guid >> 48 not in (0xF110, 0xF120):
                    continue
                entry = (guid >> 24) & 0xFFFFFF
                kind = types.get(entry)
                if kind is None or (packet['opcode'] == SMSG_DUEL_REQUESTED and kind != 16):
                    continue
                if packet['opcode'] == SMSG_QUESTGIVER_QUEST_DETAILS and kind != 2:
                    continue
                example = (trace['header']['scenario'], entry)
                covered[kind] = min(example, covered.get(kind, example))

    names = {kind: NAMES.get(kind, 'unknown') for kind in users}
    return dict(users), covered, HANDLED & users.keys(), names
