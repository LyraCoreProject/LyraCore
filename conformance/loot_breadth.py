"""Loot source breadth over patch-10 World Source rows and Golden Traces."""

from collections import defaultdict

from item_breadth import ITEM_HIGH_GUID, OBJECT_ENTRY, UPDATE_OBJECT_OPCODES, value


KEY = 'loot_sources'
TITLE = 'Loot sources'
UNIT = 'loot row (template, item, group, patch min, patch max)'
METHOD = (
    'Each patch-10 row in a loot source table counts once for its source. A reference link '
    'counts in its source table, and shared reference definitions carry no separate weight. '
    'A Golden Trace must show a matching direct item and count in a successful loot response '
    'or templated mail attachment after opening. Coverage measures source kinds. '
    'Handled means the Module consumes World Source loot for that kind.'
)

NAMES = {
    'creature': 'Creature corpse',
    'gameobject': 'GameObject',
    'pickpocketing': 'Creature pickpocketing',
    'skinning': 'Creature skinning',
    'fishing': 'Fishing area',
    'item': 'Item container',
    'disenchant': 'Disenchanting',
    'mail': 'Templated mail',
}
# The Module grants fixed disenchant materials via professions::apply_disenchant.
HANDLED = NAMES.keys() - {'disenchant'}

SMSG_LOOT_RESPONSE = 0x160
SMSG_MAIL_LIST_RESULT = 0x23B


def latest_templates(connection, table, columns):
    return connection.execute(f'''
        SELECT entry, {columns} FROM {table}
        JOIN (SELECT entry, MAX(patch) AS patch FROM {table}
              WHERE patch <= 10 GROUP BY entry) USING (entry, patch)
    ''')


def direct_matches(rows, item, count):
    for key, minimum, maximum in rows:
        if key[1] == item and 0 < minimum <= count <= maximum:
            yield key


def source_candidates(guid, loot_type, creatures, gameobjects, inventory, disenchant):
    high = guid >> 48
    entry = (guid >> 24) & 0xFFFFFF
    if high == 0xF130 and entry in creatures:
        corpse, pocket, skin = creatures[entry]
        if loot_type == 1:
            return [('creature', corpse)]
        if loot_type == 2:
            # vmangos sends the pickpocket type for skinning as well.
            return [('pickpocketing', pocket), ('skinning', skin)]
    elif high == 0xF110 and entry in gameobjects:
        kind, loot_id = gameobjects[entry]
        if loot_type == 1 and kind == 3:
            return [('gameobject', loot_id)]
        if loot_type == 3 and kind == 17:
            return [('fishing', None)]
        if loot_type == 3 and kind == 25:
            # A failed cast on a fishing hole can instead roll the entry-0 junk table.
            return [('gameobject', loot_id), ('fishing', 0)]
    elif high == ITEM_HIGH_GUID and guid in inventory:
        item = inventory[guid]
        if loot_type == 1:
            return [('item', item)]
        if loot_type == 4:
            return [('disenchant', disenchant.get(item, 0))]
    return []


def observations(trace, creatures, gameobjects, disenchant):
    inventory = defaultdict(dict)
    for packet in trace['packets']:
        fields = packet['fields']
        entries = inventory[packet.get('character')]
        opcode = packet['opcode']
        if opcode in UPDATE_OBJECT_OPCODES:
            for block in value(fields, 'objects', []):
                obj = block['value']
                guid = value(obj, 'guid')
                words = value(obj, 'values', {})
                if guid >> 48 == ITEM_HIGH_GUID and OBJECT_ENTRY in words:
                    entries[guid] = value(words, OBJECT_ENTRY)
        if packet['checkpoint'] == 'opening':
            continue
        if opcode == SMSG_MAIL_LIST_RESULT:
            for block in value(fields, 'mails', []):
                mail = block['value']
                if template := value(mail, 'template'):
                    yield [('mail', template)], value(mail, 'item_entry'), value(mail, 'item_count')
        elif opcode == SMSG_LOOT_RESPONSE:
            sources = source_candidates(value(fields, 'guid'), value(fields, 'loot_type'),
                                        creatures, gameobjects, entries, disenchant)
            for block in value(fields, 'items', []):
                item = block['value']
                yield sources, value(item, 'entry'), value(item, 'count')


def loot_evidence(trace, creatures, gameobjects, disenchant, rows):
    for candidates, item, count in observations(trace, creatures, gameobjects, disenchant):
        sources = {kind: rows[kind].get(entry, ()) for kind, entry in candidates
                   if entry != 0 or kind == 'fishing'}
        matches = {kind: list(direct_matches(drops, item, count)) for kind, drops in sources.items()}
        matching_kinds = [kind for kind, keys in matches.items() if keys]
        if len(matching_kinds) == 1:
            kind = matching_kinds[0]
            if not any(minimum < 0 for other, drops in sources.items() if other != kind
                       for _, minimum, _ in drops):
                yield kind, min(matches[kind])


def loot_templates(connection):
    creatures = {entry: (corpse, pocket, skin) for entry, corpse, pocket, skin in latest_templates(
        connection, 'creature_template', 'loot_id, pickpocket_loot_id, skinning_loot_id')}
    gameobjects = {entry: (kind, loot_id) for entry, kind, loot_id in latest_templates(
        connection, 'gameobject_template', 'type, data1')}
    disenchant = dict(latest_templates(connection, 'item_template', 'disenchant_id'))
    return creatures, gameobjects, disenchant


def measure(connection, traces):
    creatures, gameobjects, disenchant = loot_templates(connection)
    users, rows = {}, {}
    for kind in NAMES:
        users[kind] = set()
        rows[kind] = defaultdict(list)
        for entry, item, group, start, end, minimum, maximum, chance in connection.execute(f'''
            SELECT entry, item, groupid, patch_min, patch_max, mincountOrRef, maxcount,
                   ChanceOrQuestChance
            FROM {kind}_loot_template WHERE 10 BETWEEN patch_min AND patch_max
        '''):
            key = (entry, item, group, start, end)
            users[kind].add(key)
            # Keep inactive rolls in the census but exclude them from packet matching.
            if (minimum < 0 and chance != 0) or (item and 0 < minimum <= maximum
                                                 and (chance != 0 or group)):
                rows[kind][entry].append((key, minimum, maximum))
    # The fishing response identifies the bobber, while its area is absent from the packet.
    # A compatible fishing row is a witness for the source kind.
    rows['fishing'][None] = [row for drops in rows['fishing'].values() for row in drops]

    covered = {}
    for trace in traces:
        header = trace['header']
        if header['origin']['kind'] != 'golden':
            continue
        for kind, key in loot_evidence(trace, creatures, gameobjects, disenchant, rows):
            example = (header['scenario'], key)
            covered[kind] = min(covered.get(kind, example), example)
    return users, covered, HANDLED & users.keys(), NAMES
