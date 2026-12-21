"""Equipment selection breadth from World Source item templates and Golden Traces."""

from collections import defaultdict


KEY = 'inventory_types'
TITLE = 'Equipment inventory types'
METHOD = (
    'Each item template at its latest patch through 10 with a nonzero inventory type counts once. '
    'A Golden Trace must show a changed equipped item or selected ammunition after opening. '
    'Handled means the Module has an equip or ammunition selection path for the type.'
)
UNIT = 'item'

PATCH = 10
# Build 5875. The equip and equipped-bag GUID pairs end before backpack slot 23.
UPDATE_OBJECT_OPCODES = (0x0A9, 0x1F6)
CREATE_KINDS = (2, 3)
VALUES_KIND = 0
ITEM_HIGH_GUID = 0x4000
OBJECT_ENTRY = 'field_3'
EQUIP_GUID_WORDS = tuple((f'field_{i}', f'field_{i + 1}') for i in range(486, 532, 2))
PLAYER_AMMO_ID = 'field_1223'
AMMO = 24

# InventoryType in vmangos src/game/Objects/ItemPrototype.h.
NAMES = {
    1: 'Head', 2: 'Neck', 3: 'Shoulders', 4: 'Shirt', 5: 'Chest', 6: 'Waist', 7: 'Legs',
    8: 'Feet', 9: 'Wrists', 10: 'Hands', 11: 'Finger', 12: 'Trinket', 13: 'One-hand weapon',
    14: 'Shield', 15: 'Ranged weapon', 16: 'Cloak', 17: 'Two-hand weapon', 18: 'Bag',
    19: 'Tabard', 20: 'Robe', 21: 'Main-hand weapon', 22: 'Off-hand weapon', 23: 'Held off-hand',
    24: 'Ammunition', 25: 'Thrown', 26: 'Gun or wand', 27: 'Quiver', 28: 'Relic',
}
# inventory_type_to_slot handles the armor and weapon types. apply_equip_item routes bags (18),
# including stock quivers, and choose_ammo handles projectiles (24).
HANDLED = frozenset(range(1, 27)) | {28}


def value(fields, name, default=0):
    return fields.get(name, {}).get('value', default)


def equipped_guids(fields):
    for low, high in EQUIP_GUID_WORDS:
        yield value(fields, low) | (value(fields, high) << 32)


def selections(trace, item_types):
    """Yield active item entries selected in the owner's equipment, bag or ammo slots."""
    header = trace['header']
    if header['origin']['kind'] != 'golden' or 'roll_check' in trace:
        return

    item_entries = defaultdict(dict)
    owner_fields = {}
    for packet in trace['packets']:
        if packet['opcode'] not in UPDATE_OBJECT_OPCODES:
            continue
        recipient = packet.get('character')
        owner = header.get('characters', {}).get(recipient, header.get('character_guid', 0))
        if not owner:
            continue
        objects = [block['value'] for block in value(packet['fields'], 'objects', [])]
        entries = item_entries[recipient]
        # A single update packet can introduce an item and assign it to a slot together.
        for obj in objects:
            guid = value(obj, 'guid')
            words = value(obj, 'values', {})
            if guid >> 48 == ITEM_HIGH_GUID and OBJECT_ENTRY in words:
                entries[guid] = value(words, OBJECT_ENTRY)

        for obj in objects:
            if value(obj, 'guid') != owner:
                continue
            kind = value(obj, 'kind', None)
            words = value(obj, 'values', {})
            if kind in CREATE_KINDS:
                owner_fields[recipient] = words
                continue
            if kind != VALUES_KIND or recipient not in owner_fields:
                continue
            before = owner_fields[recipient]
            after = before | words
            owner_fields[recipient] = after
            if packet['checkpoint'] == 'opening':
                continue

            ammo = value(after, PLAYER_AMMO_ID)
            if ammo != value(before, PLAYER_AMMO_ID) and item_types.get(ammo) == AMMO:
                yield ammo
            for old, new in zip(equipped_guids(before), equipped_guids(after)):
                entry = entries.get(new)
                if new != old and entry in item_types and item_types[entry] != AMMO:
                    yield entry


def measure(connection, traces):
    """Return kind users, first trace evidence, handled kinds and readable names."""
    item_types = dict(connection.execute('''
        SELECT item.entry, item.inventory_type FROM item_template AS item
        JOIN (SELECT entry, MAX(patch) AS patch FROM item_template
              WHERE patch <= ? GROUP BY entry) AS chosen
        ON item.entry = chosen.entry AND item.patch = chosen.patch
        WHERE item.inventory_type != 0
    ''', (PATCH,)))
    users = defaultdict(set)
    for entry, kind in item_types.items():
        users[kind].add(entry)

    covered = {}
    for trace in traces:
        scenario = trace['header']['scenario']
        for entry in selections(trace, item_types):
            kind = item_types[entry]
            evidence = (scenario, entry)
            covered[kind] = min(covered.get(kind, evidence), evidence)

    names = {kind: NAMES.get(kind, 'Unknown inventory type') for kind in users}
    return dict(users), covered, set(users) & HANDLED, names
