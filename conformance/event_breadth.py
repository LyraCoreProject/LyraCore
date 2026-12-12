"""World event mechanism breadth for patch 10."""

from collections import defaultdict
from functools import cache


KEY = 'world_events'
TITLE = 'World event mechanisms'
UNIT = 'event'
METHOD = (
    'Each enabled patch-10 event counts once per calendar or authored mechanism it uses. '
    'Event links distinguish positive and negative creature and GameObject spawns, positive '
    'pool gates, quest offers, creature overrides, mail and condition consumers. '
    'Coverage requires direct Golden Trace evidence. A quest offer must name both the '
    'event quest and an authored giver, and menu entries must have the available-quest icon. '
    'Passive spawn visibility gives no credit.'
)

LABELS = {
    1: 'Calendar schedule',
    2: 'Darkmoon Faire schedule',
    3: 'Other hardcoded schedule',
    4: 'Creature appears during event',
    5: 'Creature appears outside event',
    6: 'GameObject appears during event',
    7: 'GameObject appears outside event',
    8: 'Pool activated by event',
    9: 'Quest availability',
    10: 'Creature template override',
    11: 'Creature equipment override',
    12: 'Creature model override',
    13: 'Creature start spell',
    14: 'Creature end spell',
    15: 'Event mail',
    16: 'Gossip menu condition',
    17: 'Gossip option condition',
    18: 'Vendor condition',
    19: 'Creature loot condition',
    20: 'Fishing loot condition',
    21: 'EventAI rule condition',
    22: 'Script command condition',
    23: 'Area trigger condition',
}
# Module game_events, creatures/event_data and shared ActiveGameEvent condition.
HANDLED = LABELS.keys() - {3, 12, 22}
DARKMOON = {4, 5, 23, 24}

CONSUMERS = {
    16: ('SELECT condition_id FROM gossip_menu',),
    17: ('SELECT condition_id FROM gossip_menu_option',),
    18: ('SELECT condition_id FROM npc_vendor', 'SELECT condition_id FROM npc_vendor_template'),
    19: ('''SELECT condition_id FROM creature_loot_template
            WHERE 10 BETWEEN patch_min AND patch_max''',),
    20: ('''SELECT condition_id FROM fishing_loot_template
            WHERE 10 BETWEEN patch_min AND patch_max''',),
    21: ('SELECT condition_id FROM creature_ai_events',),
    22: ('SELECT condition_id FROM creature_ai_scripts',
         'SELECT condition_id FROM quest_end_scripts'),
    23: ('''SELECT required_condition FROM areatrigger_teleport
            JOIN (SELECT id, MAX(patch) AS patch FROM areatrigger_teleport
                  WHERE patch <= 10 GROUP BY id) USING (id, patch)''',),
}


def condition_users(connection, users, events):
    rows = {entry: (kind, values) for entry, kind, *values in connection.execute('''
        SELECT condition_entry, type, value1, value2, value3, value4 FROM conditions
    ''')}

    @cache
    def used_events(condition):
        kind, values = rows.get(condition, (0, ()))
        if kind == 12:  # CONDITION_ACTIVE_GAME_EVENT, including reverse-result rows.
            return {values[0]} & events
        if kind in (-3, -2, -1):
            # vmangos requires logical operands to have lower IDs than the parent.
            operands = values[:1] if kind == -3 else values
            return set().union(*(used_events(child) for child in operands if 0 < child < condition))
        return set()

    for kind, queries in CONSUMERS.items():
        for query in queries:
            for condition, in connection.execute(query):
                found = used_events(condition)
                if found:
                    users[kind].update(found)


def spawn_users(connection, users, events):
    for table, positive, negative in (('creature', 4, 5), ('gameobject', 6, 7)):
        for event, pooled in connection.execute(f'''
            SELECT link.event,
                EXISTS (SELECT 1 FROM pool_{table} AS pool
                        WHERE pool.guid = spawn.guid AND 10 BETWEEN pool.patch_min AND pool.patch_max)
                OR EXISTS (SELECT 1 FROM pool_{table}_template AS pool
                        WHERE pool.id = spawn.id AND 10 BETWEEN pool.patch_min AND pool.patch_max)
            FROM game_event_{table} AS link JOIN {table} AS spawn USING (guid)
            WHERE 10 BETWEEN spawn.patch_min AND spawn.patch_max AND spawn.spawn_flags & 2 = 0
        '''):
            if abs(event) in events:
                users[negative if event < 0 else 8 if pooled else positive].add(abs(event))


def quest_events(connection, events):
    quests = defaultdict(set)
    for quest, event in connection.execute('''
        SELECT link.quest, link.event FROM game_event_quest AS link
        WHERE link.patch_min <= 10 AND EXISTS (
            SELECT 1 FROM quest_template WHERE entry = link.quest AND patch <= 10
        )
    '''):
        if event in events:
            quests[quest].add(event)
    return quests


def universe(connection):
    users = defaultdict(set)
    events = set()
    for event, hardcoded in connection.execute('''
        SELECT entry, hardcoded FROM game_event
        WHERE entry > 0 AND length > 0 AND disabled = 0 AND 10 BETWEEN patch_min AND patch_max
    '''):
        events.add(event)
        kind = 1 if not hardcoded else 2 if event in DARKMOON else 3
        users[kind].add(event)
    spawn_users(connection, users, events)
    quests = quest_events(connection, events)
    if quests:
        users[9].update(set().union(*quests.values()))
    for event, *fields in connection.execute('''
        SELECT event, entry_id, equipment_id, display_id, spell_start, spell_end
        FROM game_event_creature_data AS data
        JOIN (SELECT guid, event, MAX(patch) AS patch FROM game_event_creature_data
              WHERE patch <= 10 GROUP BY guid, event) USING (guid, event, patch)
        JOIN creature USING (guid)
        WHERE 10 BETWEEN creature.patch_min AND creature.patch_max AND creature.spawn_flags & 2 = 0
    '''):
        if event in events:
            for kind, value in enumerate(fields, start=10):
                if value:
                    users[kind].add(event)
    for event, in connection.execute('SELECT DISTINCT event FROM game_event_mail'):
        if abs(event) in events:
            users[15].add(abs(event))
    condition_users(connection, users, events)
    return users, quests


def offered_quests(packet):
    fields = packet['fields']
    if packet['opcode'] == 0x0188:  # SMSG_QUESTGIVER_QUEST_DETAILS
        yield fields.get('entry', {}).get('value')
    elif packet['opcode'] in (0x017D, 0x0185):  # Gossip menu or quest list.
        for quest in fields.get('quests', {}).get('value', []):
            details = quest['value']
            if details.get('icon', {}).get('value') == 5:  # DIALOG_STATUS_AVAILABLE
                yield details['entry']['value']


def measure(connection, traces):
    users, quests = universe(connection)
    givers = {
        high: set(connection.execute(f'''
            SELECT id, quest FROM {table}_questrelation WHERE 10 BETWEEN patch_min AND patch_max
        '''))
        for high, table in ((0xF130, 'creature'), (0xF110, 'gameobject'))
    }
    covered = {}
    for trace in traces:
        if trace['header']['origin']['kind'] != 'golden':
            continue
        for packet in trace['packets']:
            guid = packet['fields'].get('guid', {}).get('value', 0)
            related = givers.get(guid >> 48)
            if related is None:
                continue
            giver = (guid >> 24) & 0xFFFFFF
            for quest in offered_quests(packet):
                if (giver, quest) not in related:
                    continue
                # An offer shared by several events cannot identify which event enabled it.
                if len(quests.get(quest, ())) == 1:
                    event, = quests[quest]
                    example = trace['header']['scenario'], event
                    covered[9] = min(example, covered.get(9, example))
    return dict(users), covered, HANDLED & users.keys(), {kind: LABELS[kind] for kind in users}
