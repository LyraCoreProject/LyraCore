"""On-use charge policies and spell-applied item enchantments."""

from collections import defaultdict

from item_breadth import (
    CREATE_KINDS, ITEM_HIGH_GUID, OBJECT_ENTRY, PATCH, UPDATE_OBJECT_OPCODES, VALUES_KIND, value,
)
from spell_counts import latest


KEY = 'item_use_charges'
TITLE = 'Item use charge policies'
UNIT = 'item'
METHOD = (
    'Each item template at its latest patch through 10 counts once per on-use charge sign. '
    'Coverage requires a Golden Spell Go naming the item GUID and a matching on-use spell. '
    'Handled means the Module has a charge policy for that sign.'
)
NAMES = {-1: 'Expendable charges', 0: 'Unlimited uses', 1: 'Retained after final charge'}
SMSG_SPELL_GO = 0x132


def golden_traces(traces):
    return (trace for trace in traces
            if trace['header']['origin']['kind'] == 'golden' and 'roll_check' not in trace)


def item_updates(packet):
    if packet['opcode'] in UPDATE_OBJECT_OPCODES:
        for block in value(packet['fields'], 'objects', []):
            obj = block['value']
            guid = value(obj, 'guid')
            if guid >> 48 == ITEM_HIGH_GUID:
                yield guid, value(obj, 'kind', None), value(obj, 'values', {})


def on_use_slots(connection):
    columns = ', '.join(f'i.{field}_{slot}' for slot in range(1, 6)
                        for field in ('spellid', 'spelltrigger', 'spellcharges'))
    slots = defaultdict(set)
    for entry, *values in connection.execute(f'''
        SELECT i.entry, {columns} FROM item_template i
        JOIN (SELECT entry, MAX(patch) AS patch FROM item_template
              WHERE patch <= ? GROUP BY entry) chosen
        ON i.entry = chosen.entry AND i.patch = chosen.patch
    ''', (PATCH,)):
        for spell, trigger, charges in zip(values[::3], values[1::3], values[2::3]):
            if spell > 0 and trigger == 0:
                slots[entry, spell].add((charges > 0) - (charges < 0))
    return slots


def measure(connection, traces):
    slots = on_use_slots(connection)
    users = defaultdict(set)
    for (entry, _), kinds in slots.items():
        for kind in kinds:
            users[kind].add(entry)

    covered = {}
    for trace in golden_traces(traces):
        scenario = trace['header']['scenario']
        entries = defaultdict(dict)
        for packet in trace['packets']:
            items = entries[packet.get('character')]
            for guid, update, words in item_updates(packet):
                if update in CREATE_KINDS:
                    items[guid] = value(words, OBJECT_ENTRY)
            if packet['opcode'] != SMSG_SPELL_GO or packet['checkpoint'] == 'opening':
                continue
            fields = packet['fields']
            entry = items.get(value(fields, 'cast_item'))
            kinds = slots.get((entry, value(fields, 'spell')), ())
            # Spell Go does not carry the slot index. Conflicting signs are ambiguous.
            if len(kinds) == 1:
                kind, = kinds
                evidence = (scenario, entry)
                covered[kind] = min(covered.get(kind, evidence), evidence)

    return dict(users), covered, set(users), {kind: NAMES[kind] for kind in users}


class Enchantments:
    KEY = 'item_enchantments'
    TITLE = 'Spell-applied item enchantments'
    UNIT = 'spell'
    METHOD = (
        'Each spell template at its latest build through 5875 counts once per enchantment kind. '
        'Coverage requires Golden Spell Go and the matching enchantment ID changing in the '
        'target item slot in the same checkpoint. Handled requires a World Source import and cast path.'
    )
    # vmangos SpellEffects.cpp and ItemDefines.h. Each slot holds ID, duration and charges.
    FIELDS = {53: 'field_22', 54: 'field_25'}
    NAMES = {53: 'Permanent enchantment', 54: 'Temporary enchantment'}

    @classmethod
    def measure(cls, connection, traces):
        columns = ['entry'] + [f'{field}{slot}' for slot in range(1, 4)
                               for field in ('effect', 'effectMiscValue')]
        effects = defaultdict(set)
        users = defaultdict(set)
        for spell, *values in latest(connection, 'spell_template', 'entry', columns):
            for kind, enchant in zip(values[::2], values[1::2]):
                if kind in cls.FIELDS and enchant > 0:
                    effects[spell].add((kind, enchant))
                    users[kind].add(spell)

        covered = {}
        for trace in golden_traces(traces):
            scenario = trace['header']['scenario']
            states = defaultdict(dict)
            casts = set()
            changes = set()
            for packet in trace['packets']:
                checkpoint = packet['checkpoint']
                items = states[packet.get('character')]
                for guid, update, words in item_updates(packet):
                    if update in CREATE_KINDS:
                        items[guid] = words
                    elif update == VALUES_KIND and guid in items:
                        before = items[guid]
                        items[guid] = before | words
                        if checkpoint != 'opening':
                            for kind, field in cls.FIELDS.items():
                                enchant = value(words, field)
                                if enchant and enchant != value(before, field):
                                    changes.add((checkpoint, guid, kind, enchant))
                if packet['opcode'] == SMSG_SPELL_GO and checkpoint != 'opening':
                    fields = packet['fields']
                    spell = value(fields, 'spell')
                    target = value(value(fields, 'targets', {}), 'item')
                    if target >> 48 == ITEM_HIGH_GUID and spell in effects:
                        casts.add((checkpoint, target, spell))
            for checkpoint, target, spell in casts:
                for kind, enchant in effects[spell]:
                    if (checkpoint, target, kind, enchant) in changes:
                        evidence = (scenario, spell)
                        covered[kind] = min(covered.get(kind, evidence), evidence)

        # The importer maps effect 54. Effect 53 falls through to E_SCRIPTED.
        return dict(users), covered, set(users) & {54}, {kind: cls.NAMES[kind] for kind in users}
