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


def unit_field(values, index):
    return values.get(f'field_{index}', {}).get('value', 0)


def cast_hit(packet, caster, spell, target):
    return (packet['opcode'] == 306 and field(packet, 'caster') == caster
            and field(packet, 'spell') == spell
            and field(packet, 'hits') == [{'type': 'guid', 'value': target}])


def _missing_aura_cast(trace, player, subject, recipient, spell):
    hit = combat = False
    for packet in trace['packets']:
        checkpoint, opcode = packet['checkpoint'], packet['opcode']
        if opcode == 169:
            for obj in field(packet, 'objects') or ():
                unit = obj['value']
                if unit.get('guid', {}).get('value') == recipient:
                    values = unit.get('values', {}).get('value', {})
                    if any(unit_field(values, slot) == spell for slot in range(47, 95)):
                        return False
        if checkpoint == 'pull':
            hit |= cast_hit(packet, player, 7295, subject)
            combat |= (hit and opcode == 323 and field(packet, 'attacker') == subject
                       and field(packet, 'victim') == player)
            if not combat:
                continue
            if recipient == subject and cast_hit(packet, subject, spell, subject):
                return True
            if (recipient == player and opcode == 305 and field(packet, 'caster') == subject
                    and field(packet, 'spell') == spell and (field(packet, 'duration') or 0) > 0
                    and (field(packet, 'targets') or {}).get('unit', {}).get('value') == player):
                return True
    return False


def event_commands(connection, trace):
    """Yield event type, command, event ID, script ID and row ID for both breadth measures."""
    if not golden(trace):
        return
    scripts = {
        'creature_script_behavior': (22, 0, wave_evidence),
        'eventai_ooc_talk': (1, 0, idle_talk_evidence),
        'eventai_aggro_talk': (4, 0, aggro_talk_evidence),
        'eventai_hp_rejuvenation': (2, 15, hp_evidence),
        'eventai_range_corruption': (9, 15, range_evidence),
        'eventai_timer_cat': (0, 15, combat_timer_evidence),
    }
    scenario = trace['header']['scenario']
    if scenario in scripts:
        kind, command, evidence = scripts[scenario]
        match = evidence(connection, trace)
        if match:
            yield kind, command, *match
        return

    header = trace['header']
    player = header.get('character_guid')
    if not player or header.get('behavior') != 'creature_script_behavior':
        return
    entries = {
        'eventai_reflection': 8923,
        'eventai_soul_drain': 12475,
        'eventai_totem_evade': 16385,
        'eventai_los_dreamscythe': 5721,
        'eventai_death_pyron': 9026,
        'eventai_spawn_dorius': 8284,
        'eventai_emote_taruc': 14859,
        'eventai_spawn_zumrah': 7271,
        'eventai_hit_gelk': 12239,
        'eventai_root_dispel': 9376,
        'eventai_flee_zalazane': 3205,
    }
    entry = entries.get(scenario)
    if not entry:
        return
    units = dict(opening_units(trace))
    subjects = [guid for guid in units if fixture_entry(guid, entry)]
    if len(subjects) != 1 or player not in units:
        return
    subject, = subjects
    initial = units[subject]['values']['value']
    if unit_field(initial, 3) != entry or unit_field(initial, 22) <= 0:
        return

    def match(kind, command, first, second, arg, arg2=0, arg3=0, *, target=0, flags=0, text=0):
        rows = connection.execute('''
            SELECT e.id, s.id, s.rowid
            FROM creature_ai_events e JOIN creature_ai_scripts s ON s.id=e.action1_script
            WHERE e.creature_id=? AND e.event_type=? AND e.event_param1=? AND e.event_param2=?
              AND e.condition_id=0 AND e.event_inverse_phase_mask=0 AND e.event_chance=100
              AND e.action2_script=0 AND e.action3_script=0
              AND s.command=? AND s.datalong=? AND s.datalong2=? AND s.datalong3=? AND s.target_type=?
              AND s.delay=0 AND s.condition_id=0 AND s.data_flags=?
              AND s.dataint=? AND s.dataint2=0 AND s.dataint3=0 AND s.dataint4=0
        ''', (entry, kind, first, second, command, arg, arg2, arg3, target, flags, text)).fetchall()
        if len(rows) == 1:
            yield kind, command, *rows[0]

    if entry == 5721:
        if dist(position(units[player]), position(units[subject])) >= 80:
            return
        text = connection.execute('SELECT male_text FROM broadcast_text WHERE entry=6220').fetchone()
        for packet in trace['packets']:
            if packet['checkpoint'] != 'opening':
                continue
            if packet['opcode'] == 323 and field(packet, 'attacker') == subject:
                return
            if (text and packet['opcode'] == 150 and field(packet, 'kind') == 12
                    and field(packet, 'guid') == subject and field(packet, 'target') == player
                    and field(packet, 'text') == sha256(text[0].encode()).hexdigest()):
                yield from match(10, 0, 1, 80, 0, text=6220)
                return
        return

    if entry == 16385:
        # The totem does not melee. Its target and combat flag establish combat.
        hit = combat = vanished = stopped = False
        for packet in trace['packets']:
            opcode = packet['opcode']
            if packet['checkpoint'] == 'pull':
                hit |= cast_hit(packet, player, 7482, subject)
                if hit and opcode == 169:
                    for obj in field(packet, 'objects') or ():
                        unit = obj['value']
                        if unit.get('guid', {}).get('value') == subject:
                            values = unit.get('values', {}).get('value', {})
                            target = unit_field(values, 16) | (unit_field(values, 17) << 32)
                            combat = (target == player and unit_field(values, 46) & 0x80000
                                      and 0 < unit_field(values, 22) < unit_field(values, 28))
            if packet['checkpoint'] != 'vanish' or not combat:
                continue
            vanished |= cast_hit(packet, player, 1856, player)
            stopped |= (vanished and opcode == 324 and field(packet, 'attacker') == subject
                        and field(packet, 'victim') == player and field(packet, 'dead') == 0)
            if stopped and opcode == 170 and field(packet, 'guid') == subject:
                yield from match(7, 18, 0, 0, 0)
                return
        return


    if entry == 8923:
        if _missing_aura_cast(trace, player, subject, subject, 9941):
            yield from match(27, 15, 9941, 1, 9941, flags=4)
        return
    if entry == 12475:
        if _missing_aura_cast(trace, player, subject, player, 20656):
            yield from match(28, 15, 20656, 1, 20656, 1, target=1)
        return

    if entry == 9026:
        # A death line must follow the kill of the same fixture by the pulling Character.
        hit = False
        for index, packet in enumerate(trace['packets']):
            if packet['checkpoint'] != 'pull':
                continue
            hit |= cast_hit(packet, player, 26667, subject)
            if (hit and packet['opcode'] == 501 and field(packet, 'killer') == player
                    and field(packet, 'victim') == subject):
                after = {'packets': trace['packets'][index + 1:]}
                row = scripted_talk_evidence(connection, after, 'pull', entry, 6,
                                             lambda speaker, target: (speaker, target) == (subject, player))
                if row:
                    yield 6, 0, *row
                return
        return

    if entry == 8284:
        # UNIT_FIELD_BYTES_1 low byte. The two immunity flags also exist on
        # the template, so they cannot establish that command 4 ran.
        if unit_field(initial, 138) & 255 == 7:
            yield from match(11, 28, 0, 0, 7)
        return

    if entry == 14859:
        if any(p['checkpoint'] == 'idle' and p['opcode'] == 259
               and field(p, 'guid') == subject and field(p, 'emote') == 7
               for p in trace['packets']):
            yield from match(1, 1, 8000, 9000, 7)
        return

    if entry == 7271:
        flags = connection.execute('''
            SELECT static_flags1 FROM creature_template
            WHERE entry=7271 AND patch<=10 AND ai_name='EventAI'
            ORDER BY patch DESC LIMIT 1
        ''').fetchone()
        if flags and not flags[0] & 0x20 and unit_field(initial, 46) & 0x100:
            yield from match(11, 4, 0, 0, 46, 256, 1)
        return

    if entry == 3205:
        # Creature::DoFlee emits broadcast text 1150. A monster emote has
        # a sender name but no sender GUID, so also require the targeted hit.
        source = connection.execute('''
            SELECT c.name, b.male_text FROM creature_template c
            JOIN broadcast_text b ON b.entry=1150
            WHERE c.entry=? AND c.patch<=10 ORDER BY c.patch DESC LIMIT 1
        ''', (entry,)).fetchone()
        if not source or unit_field(initial, 22) != 100 or unit_field(initial, 28) != 100:
            return
        name, text = source
        hit = damage = low = emote = False
        for p in trace['packets']:
            if p['checkpoint'] != 'pull':
                continue
            hit |= cast_hit(p, player, 19136, subject)
            if not hit:
                continue
            if p['opcode'] == 592:
                damage |= (field(p, 'caster') == player and field(p, 'target') == subject
                           and field(p, 'spell') == 19136 and field(p, 'damage') == 165)
            if damage and p['opcode'] == 169:
                for obj in field(p, 'objects') or ():
                    unit = obj['value']
                    if unit.get('guid', {}).get('value') == subject:
                        health = unit_field(unit.get('values', {}).get('value', {}), 22)
                        low |= 0 < health <= 15
            if low and p['opcode'] == 150:
                emote |= (field(p, 'kind') == 13 and field(p, 'target') == player
                          and field(p, 'name') == sha256(name.encode()).hexdigest()
                          and field(p, 'text') == sha256(text.encode()).hexdigest())
        if low and emote:
            yield from match(2, 47, 15, 0, 0)
        return

    if entry == 9376:
        # Spell 14247 is a dummy effect. Require a prior self-cast and
        # installation of 13913, then an explicit clear of that same slot.
        applied = active = hit = False
        for p in trace['packets']:
            if p['checkpoint'] == 'opening' and cast_hit(p, subject, 13913, subject):
                applied = True
            if p['checkpoint'] == 'dispel' and cast_hit(p, player, 14247, subject):
                hit = active
            if p['opcode'] != 169:
                continue
            for obj in field(p, 'objects') or ():
                unit = obj['value']
                if unit.get('guid', {}).get('value') != subject:
                    continue
                fields = unit.get('values', {}).get('value', {})
                if 'field_47' not in fields:
                    continue
                aura = unit_field(fields, 47)
                if hit and active and p['checkpoint'] == 'dispel' and aura == 0:
                    yield from match(8, 14, 14247, -1, 13913)
                    return
                active = applied and p['checkpoint'] == 'opening' and aura == 13913
        return

    if entry == 12239:
        hit = False
        for p in trace['packets']:
            if p['checkpoint'] != 'pull':
                continue
            hit |= cast_hit(p, player, 21960, subject)
            if hit and p['opcode'] == 169:
                for obj in field(p, 'objects') or ():
                    unit = obj['value']
                    if (unit.get('guid', {}).get('value') == subject
                            and unit_field(unit.get('values', {}).get('value', {}), 3) == 13741):
                        yield from match(8, 27, 21960, -1, 13741)
                        return


def measure(connection, traces):
    users = defaultdict(set)
    for event, kind in connection.execute('SELECT id, event_type FROM creature_ai_events'):
        users[kind].add(event)

    covered = {}
    for trace in traces:
        for kind, _, event, _, _ in event_commands(connection, trace):
            example = (trace['header']['scenario'], event)
            covered[kind] = min(example, covered.get(kind, example))

    return dict(users), covered, HANDLED & users.keys(), {
        kind: NAMES.get(kind, 'unknown') for kind in users
    }
