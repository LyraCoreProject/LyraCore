"""Weighted loot-rule breadth from patch-10 World Source rows and Golden Traces."""

from collections import defaultdict
from dataclasses import dataclass

from loot_breadth import (
    ITEM_HIGH_GUID, NAMES as SOURCES, OBJECT_ENTRY, SMSG_LOOT_RESPONSE,
    SMSG_MAIL_LIST_RESULT, UPDATE_OBJECT_OPCODES, latest_templates, source_candidates, value,
)


KEY = 'loot_rules'
TITLE = 'Loot generation rules'
UNIT = 'source row per applicable rule'
METHOD = (
    'Each source row carries one unit of weight for each rule found on any of its '
    'reachable item paths. Shared reference definitions and repeat counts add no '
    'independent weight. Rule weights overlap. A post-opening Golden Trace item '
    'and count must identify a single path across plausible source templates. '
    'The witness shows a configured rule yielding an item. Condition transitions, '
    'quest eligibility checks, and drop rates require separate evidence. Handled '
    'means the Module implements the rule in some World Source loot paths.'
)
NAMES = {
    'direct': 'Independent item roll',
    'group': 'Grouped item roll',
    'equal_group': 'Zero-chance group member',
    'reference': 'Reference expansion',
    'group_reference': 'Reference selecting a group',
    'condition': 'Condition on the item or its reference',
    'quest': 'Quest-gated item',
}


@dataclass(frozen=True)
class Row:
    key: tuple
    minimum: int
    maximum: int
    chance: float
    condition: int

    @property
    def group(self):
        return self.key[2]


@dataclass(frozen=True)
class Path:
    keys: tuple
    item: int
    minimum: int
    maximum: int
    rules: frozenset


def read_rows(connection, kind, items):
    templates = defaultdict(list)
    for entry, item, group, start, end, minimum, maximum, chance, condition in connection.execute(f'''
        SELECT entry, item, groupid, patch_min, patch_max, mincountOrRef, maxcount,
               ChanceOrQuestChance, condition_id
        FROM {kind}_loot_template WHERE 10 BETWEEN patch_min AND patch_max
    '''):
        if not 0 <= group < 128:
            continue
        if minimum < 0:
            if not chance or maximum <= 0:
                continue
        elif not (item in items and 0 < minimum <= maximum
                  and (abs(chance) >= 0.000001 or (chance == 0 and group))):
            continue
        templates[entry].append(Row((kind, entry, group, item, start, end),
                                    minimum, maximum, chance, condition))
    return templates


def item_paths(rows, references, group=0, ancestors=()):
    for row in rows:
        if group and (row.minimum < 0 or row.group != group):
            continue
        rules = {'condition'} if row.condition else set()
        if row.minimum < 0:
            target = -row.minimum
            selection = (target, row.group)
            if selection in ancestors:
                continue
            rules.add('reference')
            if row.group:
                rules.add('group_reference')
            for child in item_paths(references.get(target, ()), references, row.group,
                                    (*ancestors, selection)):
                yield Path((row.key, *child.keys), child.item, child.minimum, child.maximum,
                           child.rules | rules)
        else:
            if row.group:
                rules.add('group')
                if row.chance == 0:
                    rules.add('equal_group')
            elif not ancestors:
                rules.add('direct')
            if row.chance < 0:
                rules.add('quest')
            yield Path((row.key,), row.key[3], row.minimum, row.maximum, frozenset(rules))


def matching_paths(paths, item, count):
    return {path for path in paths
            if path.item == item and path.minimum <= count <= path.maximum}


def candidates(paths, sources):
    for kind, entry in sources:
        if entry is None:
            # The bobber GUID carries no fishing area. Keep every compatible area.
            for template in paths[kind].values():
                yield from template
        elif entry or kind == 'fishing':
            yield from paths[kind].get(entry, ())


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


def analyze(connection, traces):
    """Return rule populations, witnesses, and ambiguous observations involving references."""
    creatures = {entry: (corpse, pocket, skin) for entry, corpse, pocket, skin in latest_templates(
        connection, 'creature_template', 'loot_id, pickpocket_loot_id, skinning_loot_id')}
    gameobjects = {entry: (kind, loot_id) for entry, kind, loot_id in latest_templates(
        connection, 'gameobject_template', 'type, data1')}
    disenchant = dict(latest_templates(connection, 'item_template', 'disenchant_id'))
    forbidden = {entry for entry, in connection.execute('''
        SELECT entry FROM forbidden_items
        WHERE (after_or_before = 0 AND patch <= 10) OR (after_or_before = 1 AND patch >= 10)
    ''')}
    items = disenchant.keys() - forbidden
    references = read_rows(connection, 'reference', items)
    paths = {}
    users = defaultdict(set)
    for source in SOURCES:
        paths[source] = templates = {}
        for entry, rows in read_rows(connection, source, items).items():
            templates[entry] = tuple(item_paths(rows, references))
            for path in templates[entry]:
                for rule in path.rules:
                    users[rule].add(path.keys[0])

    covered = {}
    ambiguous = set()
    for trace in traces:
        header = trace['header']
        if header['origin']['kind'] != 'golden':
            continue
        for sources, item, count in observations(trace, creatures, gameobjects, disenchant):
            matches = matching_paths(candidates(paths, sources), item, count)
            if len(matches) > 1 and any('reference' in path.rules for path in matches):
                ambiguous.add((header['scenario'], item, count,
                               tuple(sorted(path.keys for path in matches))))
            if len(matches) != 1:
                continue
            path = next(iter(matches))
            for rule in path.rules:
                witness = (header['scenario'], path.keys[0])
                covered[rule] = min(covered.get(rule, witness), witness)
    return dict(users), covered, ambiguous


def measure(connection, traces):
    users, covered, _ = analyze(connection, traces)
    return users, covered, users.keys(), NAMES
