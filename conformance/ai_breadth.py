"""Creature EventAI trigger breadth in the patch-10 World Source."""

from collections import defaultdict
from hashlib import sha256
from math import dist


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
    1: 'EVENT_T_TIMER_OOC',
    2: 'EVENT_T_HP',
    3: 'EVENT_T_MANA',
    4: 'EVENT_T_AGGRO',
    5: 'EVENT_T_KILL',
    6: 'EVENT_T_DEATH',
    7: 'EVENT_T_EVADE',
    8: 'EVENT_T_HIT_BY_SPELL',
    9: 'EVENT_T_RANGE',
    10: 'EVENT_T_OOC_LOS',
    11: 'EVENT_T_SPAWNED',
    12: 'EVENT_T_TARGET_HP',
    13: 'EVENT_T_TARGET_CASTING',
    14: 'EVENT_T_FRIENDLY_HP',
    15: 'EVENT_T_FRIENDLY_IS_CC',
    16: 'EVENT_T_FRIENDLY_MISSING_BUFF',
    17: 'EVENT_T_SUMMONED_UNIT',
    18: 'EVENT_T_TARGET_MANA',
    19: 'EVENT_T_QUEST_ACCEPT',
    20: 'EVENT_T_QUEST_COMPLETE',
    21: 'EVENT_T_REACHED_HOME',
    22: 'EVENT_T_RECEIVE_EMOTE',
    23: 'EVENT_T_AURA',
    24: 'EVENT_T_TARGET_AURA',
    25: 'EVENT_T_SUMMONED_JUST_DIED',
    26: 'EVENT_T_SUMMONED_JUST_DESPAWN',
    27: 'EVENT_T_MISSING_AURA',
    28: 'EVENT_T_TARGET_MISSING_AURA',
    29: 'EVENT_T_MOVEMENT_INFORM',
    30: 'EVENT_T_LEAVE_COMBAT',
    31: 'EVENT_T_SCRIPT',
    32: 'EVENT_T_GROUP_MEMBER_DIED',
    33: 'EVENT_T_VICTIM_ROOTED',
    34: 'EVENT_T_HIT_BY_AURA',
    35: 'EVENT_T_STEALTH_ALERT',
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


def fixture_entry(guid, entry):
    return guid >> 48 == 0xF130 and (guid >> 24) & 0xFFFFFF == entry


def scripted_talk_evidence(connection, trace, checkpoint, entry, kind, source_matches):
    matches = connection.execute('''
        SELECT e.id, s.id, s.rowid, b.male_text, b.female_text
        FROM creature_ai_events e
        JOIN creature_ai_scripts s
          ON s.id IN (e.action1_script, e.action2_script, e.action3_script)
        JOIN broadcast_text b ON b.entry = s.dataint
        WHERE e.creature_id = ? AND e.event_type = ? AND e.condition_id = 0
          AND e.event_inverse_phase_mask = 0 AND e.event_chance = 100
          AND s.command = 0 AND s.delay = 0 AND s.condition_id = 0
          AND s.datalong = 0 AND s.dataint2 = 0 AND s.dataint3 = 0 AND s.dataint4 = 0
    ''', (entry, kind)).fetchall()

    for packet in trace['packets']:
        if packet['checkpoint'] != checkpoint or packet['opcode'] != 0x96:
            continue
        speaker = field(packet, 'guid') or 0
        if (not fixture_entry(speaker, entry) or field(packet, 'kind') != 11
                or not source_matches(speaker, field(packet, 'target'))):
            continue
        rows = [(event, script, row) for event, script, row, male, female in matches
                if any(line and sha256(line.encode()).hexdigest() == field(packet, 'text')
                       for line in (male, female))]
        if len(rows) == 1:
            return rows[0]
    return None


def idle_talk_evidence(connection, trace):
    """Resolve Lord Ello Ebonlocke's out-of-combat timer to a single TALK row."""
    header = trace['header']
    if (not golden(trace) or header['scenario'] != 'eventai_ooc_talk'
            or header['behavior'] != 'creature_script_behavior'):
        return None
    return scripted_talk_evidence(connection, trace, 'idle', 263, 1,
                                  lambda _, target: target == 0)


def aggro_talk_evidence(connection, trace):
    """Resolve the Dark Iron Raider's answer to the player's ranged pull."""
    header = trace['header']
    if (not golden(trace) or header['scenario'] != 'eventai_aggro_talk'
            or header['behavior'] != 'creature_script_behavior'):
        return None
    character = header.get('character_guid')
    if not character:
        return None
    hit = set()
    for packet in trace['packets']:
        if (packet['checkpoint'] == 'pull' and packet['opcode'] == 0x132
                and field(packet, 'caster') == character and field(packet, 'spell') == 7482):
            hit.update(target['value'] for target in field(packet, 'hits') or ()
                       if target['type'] == 'guid')
    return scripted_talk_evidence(connection, trace, 'pull', 2149, 4,
                                  lambda speaker, target: speaker in hit
                                  and target in (0, character))


def opening_units(trace):
    for packet in trace['packets']:
        if packet['checkpoint'] == 'opening' and packet['opcode'] == 169:
            for obj in field(packet, 'objects') or ():
                unit = obj['value']
                if 'movement' in unit and 'values' in unit:
                    yield unit['guid']['value'], unit


def position(unit):
    coords = unit['movement']['value']['position']['value']
    return tuple(coords[k]['value'] for k in 'xyz')


def script_cast_evidence(connection, trace, scenario, entry, kind, pull, spell):
    header = trace['header']
    player = header.get('character_guid')
    if (not golden(trace) or header['scenario'] != scenario or not player
            or header['behavior'] != 'creature_script_behavior'):
        return None
    units = dict(opening_units(trace))
    subjects = [guid for guid in units if fixture_entry(guid, entry)]
    if len(subjects) != 1 or player not in units:
        return None
    subject, = subjects
    rows = connection.execute('''
        SELECT e.id, s.id, s.rowid, e.event_type, e.event_param1, e.event_param2
        FROM creature_ai_events e
        JOIN creature_ai_scripts s
          ON s.id IN (e.action1_script, e.action2_script, e.action3_script)
        WHERE e.creature_id = ? AND s.command = 15 AND s.datalong = ?
          AND e.condition_id = 0 AND e.event_inverse_phase_mask = 0
          AND e.event_chance = 100 AND e.action2_script = 0 AND e.action3_script = 0
          AND s.target_type = ? AND s.data_flags = ? AND s.condition_id = 0 AND s.delay = 0
    ''', (entry, spell, 1 if kind == 9 else 0, 8 if kind == 9 else 4)).fetchall()
    if len(rows) != 1 or rows[0][3] != kind:
        return None
    first, second = rows[0][4:]
    if kind == 0 and (first, second) != (0, 0):
        return None
    if kind == 9 and not first < dist(position(units[player]), position(units[subject])) < second:
        return None

    if kind == 2:
        values = units[subject]['values']['value']
        initial = values['field_22']['value']
        maximum = values['field_28']['value']
        if maximum <= 0 or initial * 100 // maximum <= first:
            return None

    hit = combat = damaged = crossed = rooted = False
    for packet in trace['packets']:
        if packet['checkpoint'] != 'pull':
            continue
        opcode = packet['opcode']
        if hit and opcode == 794 and field(packet, "guid") == subject:
            rooted = True
        if kind == 9 and opcode == 305 and combat and rooted:
            target = (field(packet, 'targets') or {}).get('unit', {}).get('value')
            if (field(packet, 'caster') == subject and field(packet, 'spell') == spell
                    and target == player and field(packet, 'duration') > 0):
                return rows[0][:3]
        if opcode == 306:
            hits = {h['value'] for h in field(packet, 'hits') or () if h['type'] == 'guid'}
            cast = field(packet, 'caster'), field(packet, 'spell')
            if cast == (player, pull) and hits == {subject}:
                hit = True
            if (kind != 9 and cast == (subject, spell) and hits == {subject}
                    and combat and damaged and (kind != 2 or crossed)):
                return rows[0][:3]
        if hit and opcode == 323:
            combat |= (field(packet, 'attacker'), field(packet, 'victim')) == (subject, player)
        if (hit and opcode == 592 and field(packet, 'caster') == player
                and field(packet, 'target') == subject and field(packet, 'spell') == pull):
            damaged = (field(packet, 'damage') or 0) > 0
        if kind == 2 and damaged and opcode == 169:
            for obj in field(packet, 'objects') or ():
                unit = obj['value']
                if unit.get('guid', {}).get('value') != subject:
                    continue
                values = unit.get('values', {}).get('value', {})
                if 'field_22' in values:
                    health = values['field_22']['value']
                    crossed = (0 < health < initial and second <= health * 100 // maximum <= first
                               and values.get('field_28', {}).get('value', maximum) == maximum)
    return None


def hp_evidence(connection, trace):
    return script_cast_evidence(connection, trace, 'eventai_hp_rejuvenation', 1993, 2, 6560, 774)


def range_evidence(connection, trace):
    return script_cast_evidence(connection, trace, 'eventai_range_corruption', 3183, 9, 13138, 172)


def combat_timer_evidence(connection, trace):
    return script_cast_evidence(connection, trace, 'eventai_timer_cat', 2038, 0, 7482, 5759)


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

        for kind, evidence in ((1, idle_talk_evidence), (4, aggro_talk_evidence),
                               (2, hp_evidence), (0, combat_timer_evidence), (9, range_evidence)):
            match = evidence(connection, trace)
            if match:
                example = (trace['header']['scenario'], match[0])
                covered[kind] = min(example, covered.get(kind, example))

    return dict(users), covered, HANDLED & users.keys(), {
        kind: NAMES.get(kind, 'unknown') for kind in users
    }
