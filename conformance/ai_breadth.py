"""Creature EventAI trigger breadth in the patch-10 World Source."""

from collections import defaultdict
from hashlib import sha256


KEY = 'creature_ai_events'
TITLE = 'Creature AI event types'
UNIT = 'event'
METHOD = (
    'Each creature_ai_events row in the patch-10 snapshot counts once. The Golden Trace '
    'must pair the scenario stimulus with an observable action tied to its source event row. '
    'Handling means the importer can translate the event type to a Module trigger.'
)

# Event::compile in importer/src/eventai_vmangos.rs and the Module EventAI loader.
HANDLED = {*range(19), 21, 22, 23, 24, 25, 27, 28, 36}


# CreatureEventAI.h at vmangos d9173eca.
NAMES = {
    0: 'EVENT_T_TIMER_IN_COMBAT',
    0: 'EVENT_T_TIMER_IN_COMBAT',
    1: 'EVENT_T_TIMER_OOC',
    1: 'EVENT_T_TIMER_OOC',
    2: 'EVENT_T_HP',
    2: 'EVENT_T_HP',
    3: 'EVENT_T_MANA',
    3: 'EVENT_T_MANA',
    4: 'EVENT_T_AGGRO',
    5: 'EVENT_T_KILL',
    5: 'EVENT_T_KILL',
    6: 'EVENT_T_DEATH',
    7: 'EVENT_T_EVADE',
    8: 'EVENT_T_HIT_BY_SPELL',
    8: 'EVENT_T_HIT_BY_SPELL',
    9: 'EVENT_T_RANGE',
    9: 'EVENT_T_RANGE',
    10: 'EVENT_T_OOC_LOS',
    10: 'EVENT_T_OOC_LOS',
    11: 'EVENT_T_SPAWNED',
    12: 'EVENT_T_TARGET_HP',
    12: 'EVENT_T_TARGET_HP',
    13: 'EVENT_T_TARGET_CASTING',
    13: 'EVENT_T_TARGET_CASTING',
    14: 'EVENT_T_FRIENDLY_HP',
    14: 'EVENT_T_FRIENDLY_HP',
    15: 'EVENT_T_FRIENDLY_IS_CC',
    15: 'EVENT_T_FRIENDLY_IS_CC',
    16: 'EVENT_T_FRIENDLY_MISSING_BUFF',
    16: 'EVENT_T_FRIENDLY_MISSING_BUFF',
    17: 'EVENT_T_SUMMONED_UNIT',
    17: 'EVENT_T_SUMMONED_UNIT',
    18: 'EVENT_T_TARGET_MANA',
    18: 'EVENT_T_TARGET_MANA',
    19: 'EVENT_T_QUEST_ACCEPT',
    19: 'EVENT_T_QUEST_ACCEPT',
    20: 'EVENT_T_QUEST_COMPLETE',
    20: 'EVENT_T_QUEST_COMPLETE',
    21: 'EVENT_T_REACHED_HOME',
    22: 'EVENT_T_RECEIVE_EMOTE',
    22: 'EVENT_T_RECEIVE_EMOTE',
    23: 'EVENT_T_AURA',
    23: 'EVENT_T_AURA',
    24: 'EVENT_T_TARGET_AURA',
    24: 'EVENT_T_TARGET_AURA',
    25: 'EVENT_T_SUMMONED_JUST_DIED',
    25: 'EVENT_T_SUMMONED_JUST_DIED',
    26: 'EVENT_T_SUMMONED_JUST_DESPAWN',
    26: 'EVENT_T_SUMMONED_JUST_DESPAWN',
    27: 'EVENT_T_MISSING_AURA',
    27: 'EVENT_T_MISSING_AURA',
    28: 'EVENT_T_TARGET_MISSING_AURA',
    28: 'EVENT_T_TARGET_MISSING_AURA',
    29: 'EVENT_T_MOVEMENT_INFORM',
    29: 'EVENT_T_MOVEMENT_INFORM',
    30: 'EVENT_T_LEAVE_COMBAT',
    31: 'EVENT_T_SCRIPT',
    31: 'EVENT_T_SCRIPT',
    32: 'EVENT_T_GROUP_MEMBER_DIED',
    32: 'EVENT_T_GROUP_MEMBER_DIED',
    33: 'EVENT_T_VICTIM_ROOTED',
    33: 'EVENT_T_VICTIM_ROOTED',
    34: 'EVENT_T_HIT_BY_AURA',
    34: 'EVENT_T_HIT_BY_AURA',
    35: 'EVENT_T_STEALTH_ALERT',
    35: 'EVENT_T_STEALTH_ALERT',
    36: 'EVENT_T_SPELL_HIT_TARGET',
    36: 'EVENT_T_SPELL_HIT_TARGET',
}


def field(packet, name):
    return packet['fields'].get(name, {}).get('value')


def golden(trace):
    return trace['header']['origin']['kind'] == 'golden'


def wave_evidence(connection, trace):
    """Resolve the recorded Marcus Jonathan wave to its event and TALK row."""
    if not golden(trace) or trace['header']['scenario'] != 'creature_script_behavior':
        return None
    character = trace['header'].get('character_guid')
    if not character:
        return None
    wave = False
    for packet in trace['packets']:
        if packet['checkpoint'] != 'wave':
            continue
        if packet['opcode'] == 0x105 and field(packet, 'guid') == character:
            wave = field(packet, 'text_emote') == 101
        if not wave or packet['opcode'] != 0x96 or field(packet, 'kind') != 11:
            continue
        speaker = field(packet, 'guid') or 0
        if speaker >> 48 != 0xF130 or (speaker >> 24) & 0xFFFFFF != 466:
            continue
        if field(packet, 'target') != character:
            continue
        matches = [
            (event, script, row)
            for event, script, row, male, female in connection.execute('''
                SELECT e.id, c.id, c.rowid, b.male_text, b.female_text
                FROM creature_ai_events e
                JOIN creature_ai_scripts c
                  ON c.id IN (e.action1_script, e.action2_script, e.action3_script)
                JOIN broadcast_text b ON b.entry = c.dataint
                WHERE e.creature_id = 466 AND e.event_type = 22 AND e.event_param1 = 101
                  AND c.command = 0 AND c.delay = 0 AND c.datalong = 0
                  AND c.dataint2 = 0 AND c.dataint3 = 0 AND c.dataint4 = 0
            ''')
            if any(text and sha256(text.encode()).hexdigest() == field(packet, 'text')
                   for text in (male, female))
        ]
        if len(matches) == 1:
            return matches[0]
    return None


def measure(connection, traces):
    users = defaultdict(set)
    for event, kind in connection.execute('SELECT id, event_type FROM creature_ai_events'):
        users[kind].add(event)

    covered = {}
    for trace in traces:
        match = wave_evidence(connection, trace)
        if match:
            example = (trace['header']['scenario'], match[0])
            covered[22] = min(example, covered.get(22, example))

    return dict(users), covered, HANDLED & users.keys(), {
        kind: NAMES.get(kind, 'unknown') for kind in users
    }
