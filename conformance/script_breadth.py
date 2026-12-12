"""Database script command breadth in the patch-10 World Source."""

from collections import defaultdict
from hashlib import sha256
from struct import pack, unpack

from ai_breadth import cast_hit, event_commands, field, fixture_entry, golden, opening_units, unit_field


KEY = 'db_script_commands'
TITLE = 'Database script command kinds'
UNIT = 'command row'
METHOD = (
    'Each command row in the eleven vmangos script tables in the patch-10 snapshot counts '
    'once, identified by table, script ID and SQLite row ID. Golden Trace coverage requires '
    'a recorded effect tied to a command at its known scenario trigger. Handling means the '
    'importer and Module can execute some form of the command in at least one table.'
)

# ScriptMgr.cpp Load*Scripts at vmangos d9173eca.
TABLES = (
    'areatrigger_scripts', 'creature_ai_scripts', 'creature_movement_scripts',
    'creature_spells_scripts', 'event_scripts', 'gameobject_scripts', 'generic_scripts',
    'gossip_scripts', 'quest_end_scripts', 'quest_start_scripts', 'spell_scripts',
)

# The EventAI compiler emits instructions or Relay starts for these kinds.
HANDLED = {
    0, 1, 2, 4, 7, 8, 10, 12, 13, 14, 15, 16, 18, 22, 23, 25, 26, 28, 33, 37, 39, 42, 43, 44,
    45, 46, 47, 49, 50, 51, 52, 56, 59, 87,
    # The delayed instruction compiler and Module Relay also handle these kinds.
    3, 9, 11, 21, 27, 31, 35,
}


# ScriptCommands.h at vmangos d9173eca.
NAMES = {
    0: 'SCRIPT_COMMAND_TALK',
    1: 'SCRIPT_COMMAND_EMOTE',
    2: 'SCRIPT_COMMAND_FIELD_SET',
    3: 'SCRIPT_COMMAND_MOVE_TO',
    4: 'SCRIPT_COMMAND_MODIFY_FLAGS',
    5: 'SCRIPT_COMMAND_INTERRUPT_CASTS',
    6: 'SCRIPT_COMMAND_TELEPORT_TO',
    7: 'SCRIPT_COMMAND_QUEST_EXPLORED',
    8: 'SCRIPT_COMMAND_KILL_CREDIT',
    9: 'SCRIPT_COMMAND_RESPAWN_GAMEOBJECT',
    10: 'SCRIPT_COMMAND_TEMP_SUMMON_CREATURE',
    11: 'SCRIPT_COMMAND_OPEN_DOOR',
    12: 'SCRIPT_COMMAND_CLOSE_DOOR',
    13: 'SCRIPT_COMMAND_ACTIVATE_OBJECT',
    14: 'SCRIPT_COMMAND_REMOVE_AURA',
    15: 'SCRIPT_COMMAND_CAST_SPELL',
    16: 'SCRIPT_COMMAND_PLAY_SOUND',
    17: 'SCRIPT_COMMAND_CREATE_ITEM',
    18: 'SCRIPT_COMMAND_DESPAWN_CREATURE',
    19: 'SCRIPT_COMMAND_SET_EQUIPMENT',
    20: 'SCRIPT_COMMAND_MOVEMENT',
    21: 'SCRIPT_COMMAND_SET_ACTIVEOBJECT',
    22: 'SCRIPT_COMMAND_SET_FACTION',
    23: 'SCRIPT_COMMAND_MORPH_TO_ENTRY_OR_MODEL',
    24: 'SCRIPT_COMMAND_MOUNT_TO_ENTRY_OR_MODEL',
    25: 'SCRIPT_COMMAND_SET_RUN',
    26: 'SCRIPT_COMMAND_ATTACK_START',
    27: 'SCRIPT_COMMAND_UPDATE_ENTRY',
    28: 'SCRIPT_COMMAND_STAND_STATE',
    29: 'SCRIPT_COMMAND_MODIFY_THREAT',
    30: 'SCRIPT_COMMAND_SEND_TAXI_PATH',
    31: 'SCRIPT_COMMAND_TERMINATE_SCRIPT',
    32: 'SCRIPT_COMMAND_TERMINATE_CONDITION',
    33: 'SCRIPT_COMMAND_ENTER_EVADE_MODE',
    34: 'SCRIPT_COMMAND_SET_HOME_POSITION',
    35: 'SCRIPT_COMMAND_TURN_TO',
    36: 'SCRIPT_COMMAND_MEETINGSTONE',
    37: 'SCRIPT_COMMAND_SET_INST_DATA',
    38: 'SCRIPT_COMMAND_SET_INST_DATA64',
    39: 'SCRIPT_COMMAND_START_SCRIPT',
    40: 'SCRIPT_COMMAND_REMOVE_ITEM',
    41: 'SCRIPT_COMMAND_REMOVE_OBJECT',
    42: 'SCRIPT_COMMAND_SET_MELEE_ATTACK',
    43: 'SCRIPT_COMMAND_SET_COMBAT_MOVEMENT',
    44: 'SCRIPT_COMMAND_SET_PHASE',
    45: 'SCRIPT_COMMAND_SET_PHASE_RANDOM',
    46: 'SCRIPT_COMMAND_SET_PHASE_RANGE',
    47: 'SCRIPT_COMMAND_FLEE',
    48: 'SCRIPT_COMMAND_DEAL_DAMAGE',
    49: 'SCRIPT_COMMAND_ZONE_COMBAT_PULSE',
    50: 'SCRIPT_COMMAND_CALL_FOR_HELP',
    51: 'SCRIPT_COMMAND_SET_SHEATH',
    52: 'SCRIPT_COMMAND_INVINCIBILITY',
    53: 'SCRIPT_COMMAND_GAME_EVENT',
    54: 'SCRIPT_COMMAND_SET_SERVER_VARIABLE',
    55: 'SCRIPT_COMMAND_CREATURE_SPELLS',
    56: 'SCRIPT_COMMAND_REMOVE_GUARDIANS',
    57: 'SCRIPT_COMMAND_ADD_SPELL_COOLDOWN',
    58: 'SCRIPT_COMMAND_REMOVE_SPELL_COOLDOWN',
    59: 'SCRIPT_COMMAND_SET_REACT_STATE',
    60: 'SCRIPT_COMMAND_START_WAYPOINTS',
    61: 'SCRIPT_COMMAND_START_MAP_EVENT',
    62: 'SCRIPT_COMMAND_END_MAP_EVENT',
    63: 'SCRIPT_COMMAND_ADD_MAP_EVENT_TARGET',
    64: 'SCRIPT_COMMAND_REMOVE_MAP_EVENT_TARGET',
    65: 'SCRIPT_COMMAND_SET_MAP_EVENT_DATA',
    66: 'SCRIPT_COMMAND_SEND_MAP_EVENT',
    67: 'SCRIPT_COMMAND_SET_DEFAULT_MOVEMENT',
    68: 'SCRIPT_COMMAND_START_SCRIPT_FOR_ALL',
    69: 'SCRIPT_COMMAND_EDIT_MAP_EVENT',
    70: 'SCRIPT_COMMAND_FAIL_QUEST',
    71: 'SCRIPT_COMMAND_RESPAWN_CREATURE',
    72: 'SCRIPT_COMMAND_ASSIST_UNIT',
    73: 'SCRIPT_COMMAND_COMBAT_STOP',
    74: 'SCRIPT_COMMAND_ADD_AURA',
    75: 'SCRIPT_COMMAND_ADD_THREAT',
    76: 'SCRIPT_COMMAND_SUMMON_OBJECT',
    77: 'SCRIPT_COMMAND_SET_FLY',
    78: 'SCRIPT_COMMAND_JOIN_CREATURE_GROUP',
    79: 'SCRIPT_COMMAND_LEAVE_CREATURE_GROUP',
    80: 'SCRIPT_COMMAND_SET_GO_STATE',
    81: 'SCRIPT_COMMAND_DESPAWN_GAMEOBJECT',
    82: 'SCRIPT_COMMAND_LOAD_GAMEOBJECT_SPAWN',
    83: 'SCRIPT_COMMAND_QUEST_CREDIT',
    84: 'SCRIPT_COMMAND_SET_GOSSIP_MENU',
    85: 'SCRIPT_COMMAND_SEND_SCRIPT_EVENT',
    86: 'SCRIPT_COMMAND_SET_PVP',
    87: 'SCRIPT_COMMAND_RESET_DOOR_OR_BUTTON',
    88: 'SCRIPT_COMMAND_SET_COMMAND_STATE',
    89: 'SCRIPT_COMMAND_PLAY_CUSTOM_ANIM',
    90: 'SCRIPT_COMMAND_START_SCRIPT_ON_GROUP',
    91: 'SCRIPT_COMMAND_LOAD_CREATURE_SPAWN',
    92: 'SCRIPT_COMMAND_START_SCRIPT_ON_ZONE',
    93: 'SCRIPT_COMMAND_FOLLOW_ESCORT',
    9999: 'SCRIPT_COMMAND_DISABLED',
}


def row_id(table, script, row):
    return f'{table}:{script}@{row}'


def lore_credit(connection, trace):
    """Braug's correct answer starts a gossip script that completes Test of Lore."""
    hello = False
    for packet in trace['packets']:
        if packet['checkpoint'] == 'hello' and packet['opcode'] == 0x17D:
            guid = field(packet, 'guid') or 0
            hello = (guid >> 48 == 0xF130 and (guid >> 24) & 0xFFFFFF == 4489
                     and field(packet, 'text_id') == 5820)
        if (hello and packet['checkpoint'] == 'answer' and packet['opcode'] == 0x198
                and field(packet, 'entry') == 6627):
            matches = connection.execute('''
                SELECT s.id, s.rowid
                FROM creature_template t
                JOIN gossip_menu_option o ON o.menu_id = t.gossip_menu_id
                JOIN gossip_scripts s ON s.id = o.action_script_id
                WHERE t.entry = 4489 AND t.patch = (
                    SELECT MAX(patch) FROM creature_template WHERE entry = 4489 AND patch <= 10
                ) AND o.id = 1 AND s.command = 7 AND s.datalong = 6627
            ''').fetchall()
            if len(matches) == 1:
                yield 7, row_id('gossip_scripts', *matches[0])


def felsteed_cast(connection, trace):
    """Summon Felsteed's script casts Summon Nightmare on the same caster."""
    riders = set()
    for packet in trace['packets']:
        if packet['checkpoint'] != 'mount' or packet['opcode'] != 0x132:
            continue
        caster = field(packet, 'caster')
        spell = field(packet, 'spell')
        if caster and spell == 5784:
            riders.add(caster)
        elif caster in riders and spell == 31725:
            matches = connection.execute('''
                SELECT id, rowid FROM spell_scripts
                WHERE id = 5784 AND command = 15 AND datalong = 31725
            ''').fetchall()
            if len(matches) == 1:
                yield 15, row_id('spell_scripts', *matches[0])
                return


def _field(fields, name, default=None):
    return fields.get(name, {}).get('value', default)


def _point(fields):
    return tuple(_field(fields, axis) for axis in ('x', 'y', 'z'))


def _wire_float(value):
    return unpack('<f', pack('<f', value))[0]


def _updates(trace, checkpoint):
    for packet in trace['packets']:
        if packet['checkpoint'] == checkpoint and packet['opcode'] == 0xA9:
            yield from (item['value'] for item in _field(packet['fields'], 'objects', []))


def _creates(trace, checkpoint, entry):
    for fields in _updates(trace, checkpoint):
        guid = _field(fields, 'guid', 0)
        if (_field(fields, 'kind') in (2, 3) and _field(fields, 'object_type') == 3
                and guid >> 48 == 0xF130 and (guid >> 24) & 0xFFFFFF == entry):
            movement = _field(fields, 'movement', {})
            yield guid, _point(_field(movement, 'position', {}))


def _accepted(trace, quest):
    return any(
        _field(update, 'guid') == trace['header']['character_guid']
        and _field(_field(update, 'values', {}), 'field_198') == quest
        for update in _updates(trace, 'accept')
    )


def _quest_rows(connection, quest, giver, command):
    return connection.execute('''
        SELECT s.id, s.rowid, s.datalong, s.x, s.y, s.z, s.o
        FROM quest_template q
        JOIN quest_start_scripts s ON s.id = q.StartScript
        WHERE q.entry = ? AND s.command = ? AND s.condition_id = 0
          AND q.patch = (SELECT MAX(patch) FROM quest_template
                         WHERE entry = q.entry AND patch <= 10)
          AND EXISTS (SELECT 1 FROM creature_questrelation r
                      WHERE r.quest = q.entry AND r.id = ?
                        AND r.patch_min <= 10 AND r.patch_max >= 10)
    ''', (quest, command, giver)).fetchall()


def _matches_movement(fields, row, command):
    _, _, mode, x, y, z, angle = row
    if _field(fields, 'facing_angle') != _wire_float(angle):
        return False
    destination = _point(_field(fields, 'destination', {}))
    if command == 3:
        return mode == 0 and destination == tuple(map(_wire_float, (x, y, z)))
    return mode == 1 and destination == _point(_field(fields, 'position', {}))


def scripted_event_evidence(db, trace):
    h = trace['header']
    player = h.get('character_guid')
    if not golden(trace) or not player:
        return
    if h['scenario'] == 'eventai_sethir' and h.get('behavior') == 'creature_script_behavior':
        yield from _sethir(db, trace, player)
    if h['scenario'] == 'quest_morrison' and h.get('behavior') == 'quest_progress':
        yield from _morrison(db, trace, player)


def _sethir(db, trace, player):
    subject, _ = _opening_creature(trace, 6909, (16812, 14300, 500))
    unit = dict(opening_units(trace)).get(player)
    if not subject or not unit:
        return
    rows = db.execute("""
        SELECT s.id, s.rowid, t.id, t.rowid, b.male_text, b.language_id
        FROM creature_ai_events e
        JOIN creature_ai_scripts s ON s.id = e.action1_script
        JOIN generic_scripts t ON t.id = s.datalong
        JOIN conditions c ON c.condition_entry = t.condition_id
        JOIN broadcast_text b ON b.entry = t.dataint
        WHERE e.creature_id = 6909 AND e.event_type = 1 AND e.event_chance = 100
          AND e.condition_id = 0 AND e.event_inverse_phase_mask = 0
          AND e.event_param1 = 30000 AND e.event_param2 = 30000
          AND e.event_param3 = 60000 AND e.event_param4 = 60000
          AND s.command = 68 AND s.delay = 0 AND s.condition_id = 0
          AND s.target_type = 0 AND s.data_flags = 4
          AND s.datalong2 = 3 AND s.datalong3 = 0 AND s.datalong4 = 15
          AND t.command = 0 AND t.delay = 0 AND t.datalong = 0
          AND t.target_type = 0 AND t.data_flags = 1 AND t.dataint2 = 0
          AND c.type = 1 AND c.value1 = 1784 AND c.value2 = 0 AND c.flags = 0
    """).fetchall()
    if len(rows) != 1:
        return
    script, start, nested, talk, line, language = rows[0]
    if _point(_field(_field(unit, 'movement'), 'position', {})) != (16800, 14300, 500):
        return
    # The opening and stealth checkpoints account for 1600 ms of the OOC timer.
    events = []
    for p in trace['packets']:
        if p['checkpoint'] == 'stealth' and cast_hit(p, player, 1784, player):
            events.append('hit')
        if p['opcode'] == 169 and p['checkpoint'] in ('stealth', 'idle'):
            for obj in field(p, 'objects') or ():
                u = obj['value']
                values = _field(u, 'values', {})
                if _field(u, 'guid') == player and 'field_47' in values:
                    events.append(_field(values, 'field_47'))
        if (p['checkpoint'] == 'idle' and _says(p, subject, player, line, language)
                and 27000 <= p.get('received_after_ms', -1) <= 30000):
            events.append('warning')
    if events == ['hit', 1784, 'warning']:
        yield 68, row_id('creature_ai_scripts', script, start)
        yield 0, row_id('generic_scripts', nested, talk)


def _says(p, speaker, target, line, language):
    return (p['opcode'] == 150 and field(p, 'guid') == speaker and field(p, 'target') == target
            and field(p, 'kind') == 11 and field(p, 'language') == language
            and field(p, 'text') == sha256(line.encode()).hexdigest())


def _morrison(db, trace, player):
    giver, _ = _opening_creature(trace, 2058, (-8748, -2187, 140))
    mayor, _ = _opening_creature(trace, 2068, (-8720.5, -2187, 140))
    if not giver or not mayor:
        return
    # Morrison is present before acceptance. His spawn requires an active event
    # to add councilmen. The death occurs before Smithers can join at 9 s.
    rows = db.execute("""
        SELECT a.id, a.rowid, s.id, s.rowid, t.id, t.rowid, b.female_text, b.language_id,
               q.rowid
        FROM quest_template z
        JOIN quest_start_scripts a ON a.id = z.StartScript
        JOIN creature_ai_events e ON e.creature_id = 2068
        JOIN creature_ai_scripts s ON s.id = e.action1_script AND s.datalong = a.datalong
        JOIN conditions c ON c.condition_entry = s.condition_id
        JOIN conditions active ON active.condition_entry = c.value1
        JOIN conditions targets ON targets.condition_entry = c.value2
        JOIN generic_scripts t ON t.id = a.dataint2
        JOIN broadcast_text b ON b.entry = t.dataint
        JOIN generic_scripts q ON q.id = t.id AND q.command = 7
        WHERE z.entry = 452 AND z.patch = (SELECT MAX(patch) FROM quest_template
                                         WHERE entry = 452 AND patch <= 10)
          AND EXISTS (SELECT 1 FROM creature_questrelation r WHERE r.quest = z.entry
                      AND r.id = 2058 AND r.patch_min <= 10 AND r.patch_max >= 10)
          AND a.command = 61 AND a.delay = 0 AND a.datalong = 452 AND a.datalong2 = 600
          AND a.dataint = 0 AND a.dataint2 = 45204 AND a.dataint4 = 45207
          AND a.target_type = 0 AND a.data_flags = 8 AND a.condition_id = 0
          AND e.event_type = 6 AND e.event_chance = 100 AND e.event_inverse_phase_mask = 0
          AND e.condition_id = 0 AND s.command = 62 AND s.datalong2 = 1 AND s.delay = 0
          AND s.target_type = 0 AND s.data_flags = 0
          AND c.type = -1 AND c.flags = 0 AND active.type = 36 AND active.flags = 0
          AND active.value1 = a.datalong AND targets.type = 47 AND targets.flags = 0
          AND targets.value1 = a.datalong AND targets.value2 = 121
          AND t.command = 0 AND t.datalong = 0 AND t.delay = 2 AND t.dataint2 = 0
          AND t.target_type = 0 AND t.data_flags = 0 AND t.condition_id = 0
          AND q.datalong = z.entry AND q.datalong2 = 60 AND q.datalong3 = 1
          AND q.delay = 2 AND q.target_type = 0 AND q.data_flags = 0 AND q.condition_id = 0
    """).fetchall()
    if len(rows) != 1:
        return
    quest, start, script, end, callback, talk, line, language, credit = rows[0]
    events = []
    for p in trace['packets']:
        cp = p['checkpoint']
        if cp not in ('accept', 'pull'):
            continue
        if p['opcode'] == 169:
            for obj in field(p, 'objects') or ():
                u = obj['value']
                guid, values = _field(u, 'guid'), _field(u, 'values', {})
                if cp == 'accept' and guid == player and _field(values, 'field_198') == quest:
                    events.append('accept')
                if cp == 'accept' and guid == giver and _field(values, 'field_35') == 232:
                    events.append('escort')
                if cp == 'pull' and guid == mayor and _field(values, 'field_22') == 0:
                    events.append('dead')
                if cp == 'pull' and guid == giver and _field(values, 'field_35') == 68:
                    events.append('restore')
                if cp == 'pull' and guid == player and _field(values, 'field_199') == 1 << 24:
                    events.append('complete')
        if cp != 'pull':
            continue
        if cast_hit(p, player, 26667, mayor):
            events.append('hit')
        if p['opcode'] == 501 and field(p, 'killer') == player and field(p, 'victim') == mayor:
            events.append('kill')
            killed = p.get('received_after_ms')
        if p['opcode'] == 408 and field(p, 'entry') == quest:
            events.append('credit')
            credited = p.get('received_after_ms')
        if _says(p, giver, player, line, language):
            events.append('speech')
            spoken = p.get('received_after_ms')
    if events != ['accept', 'escort', 'hit', 'kill', 'dead', 'restore', 'credit', 'speech', 'complete']:
        return
    if not all(isinstance(t, int) for t in (killed, credited, spoken)):
        return
    # The server schedules the two-second callback in whole seconds.
    if not (0 < killed < credited <= spoken < 5900 and 900 <= credited - killed <= 2300
            and spoken - credited <= 200):
        return
    yield 61, row_id('quest_start_scripts', quest, start)
    yield 62, row_id('creature_ai_scripts', script, end)
    yield 7, row_id('generic_scripts', callback, credit)
    yield 0, row_id('generic_scripts', callback, talk)


def _facing_moves(connection, trace, quest, giver, initial_point, command):
    if not _accepted(trace, quest):
        return
    fixture = [guid for guid, point in _creates(trace, 'opening', giver)
               if point == tuple(map(_wire_float, initial_point))]
    if len(fixture) != 1:
        return
    rows = _quest_rows(connection, quest, giver, command)
    for packet in trace['packets']:
        if packet['checkpoint'] != 'accept' or packet['opcode'] != 0xDD:
            continue
        fields = packet['fields']
        if _field(fields, 'guid') != fixture[0] or _field(fields, 'kind') != 4:
            continue
        matches = [row[:2] for row in rows if _matches_movement(fields, row, command)]
        if len(matches) == 1:
            script, row = matches[0]
            yield command, f'quest_start_scripts:{script}@{row}'


def _opening_creature(trace, entry, position):
    matches = [(guid, _field(unit, 'values')) for guid, unit in opening_units(trace)
               if fixture_entry(guid, entry) and _field(unit, 'object_type') == 3
               and _point(_field(_field(unit, 'movement'), 'position', {})) == position]
    return matches[0] if len(matches) == 1 else (None, {})


def _jarad_salute(db, trace):
    criton, _ = _opening_creature(trace, 4924, (-3649, -4515, 9.5))
    spawn = (-3653, -4515, 9.5)
    jarad, _ = _opening_creature(trace, 4923, spawn)
    if not criton or not jarad:
        return
    participants = [g for g, _ in opening_units(trace)
                    if any(fixture_entry(g, e) for e in (4922, 4923, 4924))]
    if sorted(participants) != sorted((criton, jarad)):
        return

    # The original script contains one early salute. The second belongs to
    # Jarad's extra-target callback, three seconds after Criton's stop line.
    rows = db.execute("""
        SELECT s.datalong, a.rowid, b.rowid, f.male_text, f.language_id,
               c.male_text, c.language_id, r.datalong
        FROM creature_ai_events e
        JOIN creature_ai_scripts s ON s.id = e.action1_script
        JOIN generic_scripts a ON a.id = s.datalong
        JOIN generic_scripts b ON b.id = a.id AND b.datalong = a.datalong
        JOIN generic_scripts t ON t.id = a.id
        JOIN broadcast_text f ON f.entry = t.dataint
        JOIN generic_scripts u ON u.id = a.dataint4
        JOIN broadcast_text c ON c.entry = u.dataint
        JOIN generic_scripts r ON r.id = b.dataint4
        WHERE e.creature_id = 4924 AND e.event_type = 1 AND e.event_chance = 100
          AND e.event_param1 = 60000 AND e.event_param2 = 60000
          AND e.condition_id = 0 AND e.event_inverse_phase_mask = 0
          AND s.command = 39 AND s.delay = 0 AND s.dataint = 100 AND s.datalong = 492402
          AND s.target_type = 0 AND s.data_flags = 0 AND s.condition_id = 0
          AND a.command = 61 AND a.delay = 0 AND a.datalong = 4400 AND a.datalong2 = 120
          AND a.dataint = 0 AND a.dataint3 = 0 AND a.dataint2 = a.dataint4
          AND a.target_type = 0 AND a.data_flags = 8 AND a.condition_id = 0
          AND b.command = 63 AND b.delay = 1 AND b.target_type = 10 AND b.data_flags = 2
          AND b.target_param1 = 4923 AND b.target_param2 = 30 AND b.condition_id = 0
          AND b.dataint = 0 AND b.dataint3 = 0 AND b.dataint2 = b.dataint4
          AND t.command = 0 AND t.delay = 22 AND t.dataint = 1641 AND t.datalong = 0
          AND t.target_type = 0 AND t.data_flags = 0 AND t.condition_id = 0
          AND u.command = 0 AND u.delay = 0 AND u.dataint = 1636 AND u.datalong = 0
          AND u.target_type = 0 AND u.data_flags = 0 AND u.condition_id = 0
          AND r.command = 1 AND r.delay = 3 AND r.datalong = 66
          AND r.target_type = 0 AND r.data_flags = 0 AND r.condition_id = 0
    """).fetchall()
    if len(rows) != 1:
        return
    script, start, add, fight, common, stop, language, salute = rows[0]

    def says(p, text, lang):
        return (p['opcode'] == 150 and field(p, 'guid') == criton and field(p, 'kind') == 11
                and field(p, 'language') == lang and field(p, 'target') == 0
                and field(p, 'text') == sha256(text.encode()).hexdigest())

    def salutes(p):
        return (p['opcode'] == 259 and field(p, 'guid') == jarad and field(p, 'emote') == salute)

    events = []
    for p in trace['packets']:
        if p['checkpoint'] == 'spar':
            if salutes(p):
                events.append(('first', p.get('received_after_ms')))
            if says(p, fight, common):
                events.append(('fight', p.get('received_after_ms')))
        if p['checkpoint'] == 'timeout':
            if says(p, stop, language):
                events.append(('stop', p.get('received_after_ms')))
            if salutes(p):
                events.append(('second', p.get('received_after_ms')))
    if [event for event, _ in events] != ['first', 'fight', 'stop', 'second']:
        return
    if not all(isinstance(ms, int) for _, ms in events):
        return
    first, ready, end, second = (ms for _, ms in events)
    # Check the two script delays and the 120-second expiry across the
    # 95-second checkpoint boundary. Map time advances in whole seconds.
    if (12000 <= ready - first <= 16000 and 96000 <= 95000 + end - ready <= 102000
            and 1500 <= second - end <= 4500):
        yield 61, row_id('generic_scripts', script, start)
        yield 63, row_id('generic_scripts', script, add)
        yield from _jarad_home(db, trace, jarad, spawn)


def _jarad_home(db, trace, jarad, spawn):
    rows = db.execute("""
        SELECT h.id, h.rowid, e.id, e.rowid, h.x, h.y, h.z, h.o, m.o
        FROM generic_scripts h
        JOIN generic_scripts m ON m.id = h.id AND m.delay = h.delay
             AND m.x = h.x AND m.y = h.y AND m.z = h.z AND m.o != h.o
        JOIN generic_scripts a ON a.id = h.id AND a.command = 63 AND a.datalong = 4400
        JOIN generic_scripts e ON e.id = a.dataint4 AND e.id = a.dataint2
        WHERE h.id = 492402 AND h.command = 34 AND h.datalong = 0 AND h.delay = 2
          AND h.target_type = 10 AND h.target_param1 = 4923 AND h.target_param2 = 30
          AND h.data_flags = 2 AND h.condition_id = 0
          AND m.command = 3 AND m.datalong = 0 AND m.target_type = 10
          AND m.target_param1 = 4923 AND m.target_param2 = 30
          AND m.data_flags = 2 AND m.condition_id = 0
          AND a.target_type = 10 AND a.target_param1 = 4923 AND a.target_param2 = 30
          AND a.delay = 1 AND a.data_flags = 2 AND a.condition_id = 0
          AND e.command = 33 AND e.delay = 0 AND e.target_type = 0
          AND e.data_flags = 0 AND e.condition_id = 0
    """).fetchall()
    if len(rows) != 1:
        return
    script, home, callback, evade, x, y, z, angle, initial_angle = rows[0]
    point = tuple(map(_wire_float, (x, y, z)))
    if point == spawn:
        return
    moves = [p for p in trace['packets'] if p['checkpoint'] == 'spar'
             and p['opcode'] == 221 and field(p, 'guid') == jarad]
    events = [p for p in trace['packets'] if p['checkpoint'] == 'timeout'
              and (p['opcode'] == 150 or (field(p, 'guid') == jarad
                   and p['opcode'] in (781, 221, 782, 259)))]
    if len(moves) != 2 or [p['opcode'] for p in events] != [150, 781, 221, 782, 259, 221]:
        return
    back = events[2]
    first = moves[0]
    # The earlier walk and turn alone do not prove a home change. Evade
    # reads GetRespawnCoord and launches a separate running spline.
    for packet, origin, facing, flags in (
            (first, spawn, initial_angle, 0), (moves[1], point, angle, 0), (back, point, angle, 256)):
        if (field(packet, 'kind') != 4 or field(packet, 'flags') != flags
                or _point(field(packet, 'position') or {}) != origin
                or _point(field(packet, 'destination') or {}) != point
                or field(packet, 'facing_angle') != _wire_float(facing)):
            return
    times = [p.get('received_after_ms') for p in events]
    if (all(isinstance(t, int) for t in times) and times == sorted(times)
            and times[3] - times[0] <= 1000 and 4500 <= times[-1] - times[0] <= 7500):
        yield 34, row_id('generic_scripts', script, home)
        yield 33, row_id('generic_scripts', callback, evade)


def _waypoint(db, trace, checkpoint, guid, entry):
    rows = db.execute('''
        SELECT position_x, position_y, position_z FROM creature_movement_template
        WHERE entry = ? AND point = 1 AND path_id = 0
    ''', (entry,)).fetchall()
    if len(rows) != 1:
        return
    point = tuple(map(_wire_float, rows[0]))
    for p in trace['packets']:
        if (p['checkpoint'] == checkpoint and p['opcode'] == 221 and field(p, 'guid') == guid
                and _point(field(p, 'destination') or {}) == point):
            return p


def _event_row(db, entry, event, params, condition, command, arg, value, flags):
    rows = db.execute("""
        SELECT s.id, s.rowid FROM creature_ai_events e
        JOIN creature_ai_scripts s ON s.id=e.action1_script
        JOIN creature_template t ON t.entry=e.creature_id
        WHERE t.patch=(SELECT MAX(patch) FROM creature_template WHERE entry=t.entry AND patch<=10)
          AND t.ai_name='EventAI' AND e.creature_id=? AND e.event_type=?
          AND e.event_param1=? AND e.event_param2=? AND e.event_param3=? AND e.event_param4=?
          AND e.condition_id=? AND e.event_chance=100 AND e.event_inverse_phase_mask=0
          AND e.action2_script=0 AND e.action3_script=0
          AND s.command=? AND s.datalong=? AND s.datalong2=? AND s.data_flags=?
          AND s.delay=0 AND s.condition_id=0 AND s.target_type=0
    """, (entry, event, *params, condition, command, arg, value, flags)).fetchall()
    if len(rows) == 1:
        yield command, row_id('creature_ai_scripts', *rows[0])


def _mathredis(db, trace, guid, values):
    if _field(values, 'field_147') != 1:
        return
    packets = [p for p in trace['packets'] if p['checkpoint'] != 'opening']
    if [(p['checkpoint'], p['opcode']) for p in packets] != [
            ('hello', 381), ('answer', 382), ('answer', 169)]:
        return
    hello = packets[0]
    options = field(hello, 'options') or []
    if (field(hello, 'guid') != guid or field(hello, 'text_id') != 2994
            or len(options) != 1 or _field(options[0]['value'], 'index') != 0):
        return
    changes = [(_field(u, 'guid'), _field(u, 'kind'), _field(_field(u, 'values', {}), 'field_147'))
               for u in _updates(trace, 'answer')]
    if changes != [(guid, 0, 2)]:
        return
    rows = db.execute("""
        SELECT s.id, s.rowid, o.option_text FROM creature_template t
        JOIN gossip_menu_option o ON o.menu_id=t.gossip_menu_id
        JOIN conditions c ON c.condition_entry=o.condition_id
        JOIN gossip_scripts s ON s.id=o.action_script_id
        WHERE t.entry=9836 AND t.npc_flags=1 AND t.gossip_menu_id=2301
          AND t.patch=(SELECT MAX(patch) FROM creature_template WHERE entry=9836 AND patch<=10)
          AND o.id=0 AND o.action_menu_id=-1 AND c.type=2 AND c.value1=11732 AND c.value2=1
          AND s.command=2 AND s.datalong=147 AND s.datalong2=2 AND s.delay=0
          AND s.condition_id=0 AND s.target_type=0 AND s.data_flags=0
    """).fetchall()
    if len(rows) == 1:
        script, row, text = rows[0]
        if _field(options[0]['value'], 'text') == sha256(text.encode()).hexdigest():
            yield 2, row_id('gossip_scripts', script, row)


def creature_change_evidence(db, trace):
    h = trace['header']
    player = h.get('character_guid')
    if not golden(trace) or not player:
        return
    name = h['scenario']
    fixtures = {
        'quest_keeshan_respawn': (349, (-8750, -2187, 140), 2),
        'gossip_mathredis': (9836, (15700, 16600, 200), 2),
        'eventai_rend_winter_veil': (10429, (16800, 14300, 500), 55),
        'eventai_nullifier': (15312, (16800, 14300, 500), 29),
    }
    behavior = 'quest_progress' if name == 'quest_keeshan_respawn' else 'creature_script_behavior'
    if name not in fixtures or h.get('behavior') != behavior:
        return
    entry, origin, offset = fixtures[name]
    logins = [tuple(field(p, k) for k in ('map', 'x', 'y', 'z'))
              for p in trace['packets'] if p['checkpoint'] == 'opening' and p['opcode'] == 566]
    guid, values = _opening_creature(trace, entry, (origin[0] + offset, *origin[1:]))
    creatures = [g for g, u in opening_units(trace) if _field(u, 'object_type') == 3]
    if (logins != [(450, *origin)] or not guid or creatures != [guid]
            or _field(values, 'field_3') != entry):
        return
    if entry == 349:
        yield from _keeshan_respawn(db, trace, guid, values)
    elif entry == 9836:
        yield from _mathredis(db, trace, guid, values)
    elif entry == 10429:
        if h.get('scenario_sha256') != '1c7c7cf9fec011bca09f5667c2ef04afe5915a663fcffcc5c1428ba76392ed84':
            return
        if (_field(values, 'field_131') != 15736 or _field(values, 'field_132') != 9778
                or not db.execute("""
                    SELECT 1 FROM conditions c JOIN game_event g ON g.entry=c.value1
                    JOIN creature_template t ON t.entry=10429
                    WHERE c.condition_entry=110 AND c.type=12 AND c.value1=2 AND c.flags=0
                      AND t.display_id1=9778 AND t.display_id2=0 AND t.display_id3=0
                      AND t.display_id4=0 AND t.patch<=10
                """).fetchone()):
            return
        yield from _event_row(db, entry, 11, (0, 0, 0, 0), 110, 23, 15736, 1, 0)
    elif entry == 15312:
        if _field(values, 'field_23') != 52206 or _field(values, 'field_29', 0) != 0:
            return
        hit = aggro = False
        for p in trace['packets']:
            if p['checkpoint'] != 'pull':
                continue
            if cast_hit(p, player, 7482, guid) and field(p, 'misses') == []:
                hit = True
            if hit and p['opcode'] == 323 and field(p, 'attacker') == guid and field(p, 'victim') == player:
                aggro = True
            if p['opcode'] == 169:
                for obj in field(p, 'objects') or ():
                    u = obj['value']
                    v = _field(u, 'values', {})
                    if _field(u, 'guid') == guid and 'field_29' in v:
                        if (aggro and _field(u, 'kind') == 0 and _field(v, 'field_16') == player
                                and _field(v, 'field_29') == 52206):
                            yield from _event_row(db, entry, 4, (0, 0, 500, 500), 0, 2, 29, 52206, 4)
                        return


def _keeshan_respawn(db, trace, guid, values):
    if (_field(values, 'field_35') != 12 or not _accepted(trace, 219)
            or not _waypoint(db, trace, 'accept', guid, 349)):
        return
    if not any(_field(u, 'guid') == guid and _field(_field(u, 'values', {}), 'field_35') == 10
               for u in _updates(trace, 'accept')):
        return
    if not any(_field(u, 'guid') == trace['header']['character_guid']
               and _field(_field(u, 'values', {}), 'field_198') == 0
               for u in _updates(trace, 'abandon')):
        return
    events = []
    for p in trace['packets']:
        if p['checkpoint'] != 'leave':
            continue
        if p['opcode'] == 170:
            events.append(('destroy', field(p, 'guid')))
        if p['opcode'] == 169:
            for obj in field(p, 'objects') or ():
                u = obj['value']
                if _field(u, 'object_type') != 3:
                    continue
                v = _field(u, 'values', {})
                if (_field(u, 'kind') not in (2, 3) or _field(v, 'field_3') != 349
                        or _field(v, 'field_35') != 12 or _field(v, 'field_22') != 100
                        or _field(v, 'field_0') != guid & 0xffffffff
                        or _point(_field(_field(u, 'movement', {}), 'position', {})) != (-8748, -2187, 140)):
                    return
                events.append(('create', _field(u, 'guid')))
    if events != [('destroy', guid), ('create', guid)]:
        return
    rows = db.execute("""
        SELECT s.id, s.rowid FROM quest_template q
        JOIN creature_questrelation r ON r.quest=q.entry
        JOIN quest_start_scripts a ON a.id=q.StartScript
        JOIN conditions c ON c.condition_entry=a.dataint3
        JOIN generic_scripts s ON s.id=a.dataint4
        WHERE q.entry=219 AND r.id=349 AND 10 BETWEEN r.patch_min AND r.patch_max
          AND q.patch=(SELECT MAX(patch) FROM quest_template WHERE entry=219 AND patch<=10)
          AND a.command=61 AND a.datalong=219 AND a.datalong2=1200 AND a.delay=0
          AND a.target_type=0 AND a.data_flags=8 AND a.condition_id=0
          AND c.type=25 AND c.value1=1 AND c.value2=60 AND c.flags=0
          AND s.command=71 AND s.datalong=1 AND s.delay=0 AND s.condition_id=0
          AND s.target_type=0 AND s.data_flags=0
    """).fetchall()
    if len(rows) == 1:
        yield 71, row_id('generic_scripts', *rows[0])


def pyrewood_evidence(db, trace):
    h = trace['header']
    player = h.get('character_guid')
    if (not golden(trace) or not player or h['scenario'] != 'quest_pyrewood'
            or h['behavior'] != 'quest_progress'):
        return
    giver, _ = _opening_creature(trace, 2058, (-8748, -2187, 140))
    if h.get('scenario_sha256') != '1dba5185dce74dd9517de148ffb128fe67353d1529e2a87c38a5d00ae1d97219':
        return
    unit = dict(opening_units(trace)).get(player, {})
    if not giver or _point(_field(_field(unit, 'movement', {}), 'position', {})) != (-8750, -2187, 140):
        return
    # Condition 1014 fails the escort on source death or separation beyond 60 yards.
    rows = db.execute("""
        SELECT a.id, a.rowid, f.id, f.rowid
        FROM quest_template z
        JOIN quest_start_scripts a ON a.id = z.StartScript
        JOIN conditions c ON c.condition_entry = a.dataint3
        JOIN generic_scripts f ON f.id = a.dataint4
        WHERE z.entry = 452 AND z.patch = (SELECT MAX(patch) FROM quest_template
                                          WHERE entry = 452 AND patch <= 10)
          AND EXISTS (SELECT 1 FROM creature_questrelation r WHERE r.quest = z.entry
                      AND r.id = 2058 AND r.patch_min <= 10 AND r.patch_max >= 10)
          AND a.command = 61 AND a.delay = 0 AND a.datalong = 452 AND a.datalong2 = 600
          AND a.dataint = 0 AND a.dataint2 = 45204 AND a.dataint4 = 45207
          AND a.target_type = 0 AND a.data_flags = 8 AND a.condition_id = 0
          AND c.condition_entry = 1014 AND c.type = 25 AND c.value1 = 1
          AND c.value2 = 60 AND c.flags = 0
          AND f.command = 70 AND f.datalong = z.entry AND f.delay = 0
          AND f.target_type = 0 AND f.data_flags = 0 AND f.condition_id = 0
    """).fetchall()
    if len(rows) != 1:
        return
    script, start, callback, failure = rows[0]
    events = []
    for p in trace['packets']:
        cp, opcode = p['checkpoint'], p['opcode']
        if cp not in ('accept', 'leave'):
            continue
        if opcode == 408:
            return
        if opcode == 406:
            if cp != 'leave' or field(p, 'entry') != 452:
                return
            events.append('failure')
        if cp == 'leave' and opcode == 504 and field(p, 'area') == 2917:
            events.append('explore')
        if opcode != 169:
            continue
        for obj in field(p, 'objects') or ():
            u = obj['value']
            guid, values = _field(u, 'guid'), _field(u, 'values', {})
            if guid == giver and _field(values, 'field_22') == 0:
                return
            if _field(u, 'kind') != 0:
                continue
            if guid == player and 'field_198' in values:
                if cp != 'accept' or _field(values, 'field_198') != 452:
                    return
                events.append('accept')
            if guid == giver and cp == 'accept' and _field(values, 'field_35') == 232:
                events.append('escort')
            if guid == giver and cp == 'leave' and _field(values, 'field_147') == 2:
                events.append('restore')
            if guid == player and 'field_199' in values:
                if (cp != 'leave' or _field(values, 'field_199') != 2 << 24
                        or _field(values, 'field_200') != 1):
                    return
                events.append('failed_slot')
    if events == ['accept', 'escort', 'explore', 'failure', 'restore', 'failed_slot']:
        yield 61, row_id('quest_start_scripts', script, start)
        yield 70, row_id('generic_scripts', callback, failure)


def _keeshan(db, trace):
    guid, values = _opening_creature(trace, 349, (-8748, -2187, 140))
    if not guid or not _accepted(trace, 219):
        return
    move = _waypoint(db, trace, 'accept', guid, 349)
    for command, arg, row in db.execute('''
        SELECT s.command, s.datalong, s.rowid FROM quest_start_scripts s
        JOIN quest_template q ON q.StartScript = s.id
        JOIN creature_questrelation r ON r.quest = q.entry
        WHERE q.entry = 219 AND r.id = 349 AND 10 BETWEEN r.patch_min AND r.patch_max
          AND q.patch = (SELECT max(patch) FROM quest_template WHERE entry = 219 AND patch <= 10)
          AND s.condition_id = 0 AND s.target_type = 0 AND s.delay = 1 AND s.id = 219
    '''):
        if command == 20 and arg == 2 and move:
            yield command, row_id('quest_start_scripts', 219, row)
        if command == 22 and _field(values, 'field_35') == 12 and arg != 12 and any(
            _field(u, 'guid') == guid and _field(_field(u, 'values', {}), 'field_35') == arg
            for u in _updates(trace, 'accept')
        ):
            yield command, row_id('quest_start_scripts', 219, row)


def _credit(db, trace):
    guid, _ = _opening_creature(trace, 10668, (15702, 16600, 200))
    if not guid:
        return
    packets = [(p['checkpoint'], p['opcode'], field(p, 'text_id'), field(p, 'entry'),
                field(p, 'target'), field(p, 'count')) for p in trace['packets']
               if p['opcode'] in (381, 409) and field(p, 'guid') == guid]
    if packets != [('hello', 381, 3557, None, None, None),
                   ('inspect', 381, 3558, None, None, None),
                   ('inspect', 409, None, 4921, 10668, 1)]:
        return
    rows = db.execute('''
        SELECT s.id, s.rowid FROM gossip_menu_option o
        JOIN gossip_menu m ON m.entry = o.menu_id
        JOIN gossip_menu n ON n.entry = o.action_menu_id
        JOIN gossip_scripts s ON s.id = o.action_script_id
        JOIN conditions c ON c.condition_entry = o.condition_id
        WHERE o.action_menu_id = 2882 AND m.entry = 2881 AND m.text_id = 3557 AND n.text_id = 3558 AND o.id = 0
          AND c.type = 9 AND c.value1 = 4921 AND s.command = 83 AND s.condition_id = 0
    ''').fetchall()
    if len(rows) == 1:
        yield 83, row_id('gossip_scripts', *rows[0])


def _projections(db, trace):
    guid, _ = _opening_creature(trace, 5693, (1777, 59, -61.5))
    if not guid or not _accepted(trace, 1476):
        return
    rows = db.execute('''
        SELECT s.id, s.rowid, s.datalong, s.x, s.y, s.z, s.o
        FROM quest_start_scripts s JOIN quest_template q ON q.StartScript = s.id
        JOIN creature_questrelation r ON r.quest = q.entry
        WHERE q.entry = 1476 AND r.id = 5693 AND 10 BETWEEN r.patch_min AND r.patch_max
          AND q.patch = (SELECT max(patch) FROM quest_template WHERE entry = 1476 AND patch <= 10)
          AND s.command = 10 AND s.target_type = 0 AND s.condition_id = 0 ORDER BY s.delay
    ''').fetchall()
    if [r[2] for r in rows] != [5691, 5692]:
        return
    creates = [u for u in _updates(trace, 'accept')
               if _field(u, 'kind') in (2, 3) and _field(u, 'object_type') == 3]
    if len(creates) != len(rows):
        return
    for unit, (_, _, entry, *position) in zip(creates, rows):
        movement = _field(unit, 'movement', {})
        values = _field(unit, 'values', {})
        spawned = _field(unit, 'guid', 0)
        if (not fixture_entry(spawned, entry) or _field(values, 'field_3') != entry
                or _field(values, 'field_0') != spawned & 0xffffffff
                or (*_point(_field(movement, 'position', {})), _field(movement, 'orientation'))
                != tuple(map(_wire_float, position))):
            return
    for script, row, *_ in rows:
        yield 10, row_id('quest_start_scripts', script, row)


def _lockbox(db, trace):
    creator, _ = _opening_creature(trace, 7750, (-10632, -2989, 28.5))
    if not creator or not _accepted(trace, 2701):
        return
    rows = db.execute('''
        SELECT s.id, s.rowid, s.datalong, s.x, s.y, s.z, s.o
        FROM quest_template q JOIN quest_start_scripts s ON s.id = q.StartScript
        JOIN creature_questrelation r ON r.quest = q.entry
        WHERE q.entry = 2701 AND r.id = 7750 AND 10 BETWEEN r.patch_min AND r.patch_max
          AND q.patch = (SELECT max(patch) FROM quest_template WHERE entry = 2701 AND patch <= 10)
          AND s.command = 76 AND s.delay = 0 AND s.target_type = 0 AND s.data_flags = 0
          AND s.condition_id = 0 ORDER BY s.datalong
    ''').fetchall()
    if [r[2] for r in rows] != [141980, 141981]:
        return
    objects = [u for u in _updates(trace, 'accept')
               if _field(u, 'kind') in (2, 3) and _field(u, 'object_type') == 5]
    if len(objects) != 2:
        return
    for _, _, entry, *position in rows:
        matches = [u for u in objects if _field(_field(u, 'values', {}), 'field_3') == entry]
        if len(matches) != 1:
            return
        obj = matches[0]
        guid = _field(obj, 'guid', 0)
        values = _field(obj, 'values')
        movement = _field(obj, 'movement', {})
        actual = (*_point(_field(movement, 'position', {})), _field(movement, 'orientation'))
        if actual != tuple(map(_wire_float, position)):
            return
        if (guid >> 24 != (0xf110 << 24) | entry
                or _field(values, 'field_0') != guid & 0xffffffff
                or _field(values, 'field_1') != guid >> 32
                or _field(values, 'field_6') != creator & 0xffffffff
                or _field(values, 'field_7') != creator >> 32):
            return
    for script, row, *_ in rows:
        yield 76, row_id('quest_start_scripts', script, row)


def _mekkatorque(db, trace):
    from ai_breadth import cast_hit

    source, _ = _opening_creature(trace, 7937, (16825, 14300, 500))
    player = trace['header']['character_guid']
    if not source:
        return
    rows = db.execute('''
        SELECT s.id, s.rowid, s.datalong
        FROM creature_ai_events e JOIN creature_ai_scripts s ON s.id = e.action1_script
        WHERE e.creature_id = 7937 AND e.event_type = 4 AND e.event_chance = 100
          AND e.condition_id = 0 AND e.event_inverse_phase_mask = 0
          AND s.command = 16 AND s.datalong2 = 2 AND s.delay = 0
          AND s.condition_id = 0 AND s.target_type = 0 AND s.data_flags = 0
    ''').fetchall()
    if len(rows) != 1:
        return
    script, row, sound = rows[0]
    packets = [p for p in trace['packets'] if p['checkpoint'] == 'pull'
               and p['opcode'] in (306, 323, 632)]
    if len(packets) != 3:
        return
    hit, attack, play = packets
    if (cast_hit(hit, player, 7482, source)
            and attack['opcode'] == 323 and field(attack, 'attacker') == source
            and field(attack, 'victim') == player and play['opcode'] == 632
            and field(play, 'source') == source and field(play, 'sound') == sound):
        yield 16, row_id('creature_ai_scripts', script, row)


def _book(db, trace):
    if not _opening_creature(trace, 10304, (3178, -4324, 100))[0]:
        return
    rows = db.execute('''
        SELECT s.id, s.rowid, s.delay, s.datalong, g.id, g.guid
        FROM quest_template q JOIN quest_end_scripts s ON q.CompleteScript = s.id
        JOIN creature_involvedrelation r ON r.quest = q.entry
        JOIN gameobject g ON g.guid = s.target_param1
        WHERE q.entry = 5247 AND r.id = 10304 AND 10 BETWEEN r.patch_min AND r.patch_max
          AND q.patch = (SELECT max(patch) FROM quest_template WHERE entry = 5247 AND patch <= 10)
          AND s.command = 89 AND s.delay = 7 AND s.condition_id = 0
          AND s.data_flags = 0 AND s.target_type = 14 AND g.guid = 88
          AND 10 BETWEEN g.patch_min AND g.patch_max
    ''').fetchall()
    if len(rows) != 1:
        return
    packets = [p for p in trace['packets'] if p['checkpoint'] == 'reward'
               and p['opcode'] in (401, 179)]
    if len(packets) != 2 or packets[0]['opcode'] != 401 or field(packets[0], 'entry') != 5247:
        return
    script, row, delay, anim, entry, low = rows[0]
    packet = packets[1]
    guid = (0xf110 << 48) | (entry << 24) | low
    if (packet['opcode'] == 179 and field(packet, 'guid') == guid
            and field(packet, 'animation') == anim
            and (delay - 1) * 1000 <= packet['received_after_ms'] <= delay * 1000
            and any(_field(obj, 'guid') == guid and _field(obj, 'object_type') == 5
                    and _field(obj, 'kind') in (2, 3) for obj in _updates(trace, 'reward'))):
        yield 89, row_id('quest_end_scripts', script, row)


def _sapling(db, trace):
    giver, _ = _opening_creature(trace, 11864, (1079, 991, 107))
    if not giver:
        return
    rows = db.execute('''
        SELECT s.id, s.rowid, g.id, g.guid
        FROM quest_template q JOIN quest_end_scripts s ON q.CompleteScript = s.id
        JOIN creature_involvedrelation r ON r.quest = q.entry
        JOIN gameobject g ON g.guid = s.target_param1
        WHERE q.entry = 6301 AND r.id = 11864 AND 10 BETWEEN r.patch_min AND r.patch_max
          AND q.patch = (SELECT max(patch) FROM quest_template WHERE entry = 6301 AND patch <= 10)
          AND s.command = 41 AND s.delay = 10 AND s.condition_id = 0
          AND s.data_flags = 6 AND s.target_type = 14 AND g.guid = 33531
          AND 10 BETWEEN g.patch_min AND g.patch_max
    ''').fetchall()
    if len(rows) != 1:
        return
    script, row, entry, low = rows[0]
    guid = (0xf110 << 48) | (entry << 24) | low
    packets = [p for p in trace['packets'] if p['checkpoint'] == 'reward'
               and (p['opcode'] == 401 or (p['opcode'] in (533, 170) and field(p, 'guid') == guid))]
    if ([p['opcode'] for p in packets] == [401, 533, 170]
            and field(packets[0], 'entry') == 6301
            and 9000 <= packets[-1]['received_after_ms'] <= 10500
            and any(_field(obj, 'guid') == guid and _field(obj, 'object_type') == 5
                    for obj in _updates(trace, 'opening'))):
        yield 41, row_id('quest_end_scripts', script, row)


def object_lifecycle_evidence(db, trace):
    h = trace['header']
    if not golden(trace) or not h.get('character_guid'):
        return
    if (h.get('scenario') == 'quest_tammra_reload' and h.get('behavior') == 'quest_reward'
            and h.get('scenario_sha256') == '2c1025e36039224da24712b679393cdda5519243171962885461f90807e3ab00'):
        yield from _tammra_reload(db, trace)
    if (h.get('scenario') == 'gossip_dwarf_reset' and h.get('behavior') == 'gossip_menu'
            and h.get('scenario_sha256') == '9fe2a771f3d067667c053a4388e5c97dbee95cc03cd6bf0fc0135d4e17e4c2bc'):
        yield from _dwarf_reset(db, trace)


def _tammra_reload(db, trace):
    # Reuse the giver, reward, animation and destruction checks for command 41.
    if not any(_sapling(db, trace)):
        return
    rows = db.execute('''
        SELECT s.rowid, g.position_x, g.position_y, g.position_z
        FROM quest_end_scripts s JOIN gameobject g ON g.guid = s.datalong
        WHERE s.id = 6301 AND s.command = 82 AND s.delay = 23
          AND s.target_type = 0 AND s.data_flags = 0 AND s.condition_id = 0
          AND g.guid = 33531 AND g.id = 177927 AND g.map = 1 AND g.state = 1
          AND g.spawntimesecsmin = 30 AND 10 BETWEEN g.patch_min AND g.patch_max
    ''').fetchall()
    if len(rows) != 1:
        return
    row, *coords = rows[0]
    guid, _ = _opening_object(trace, 177927, tuple(map(_wire_float, coords)))
    if not guid or guid & 0xffffff != 33531:
        return
    opening = [u for u in _updates(trace, 'opening') if _field(u, 'guid') == guid]
    if len(opening) != 1 or _field(opening[0], "kind") not in (2, 3):
        return
    destroyed = None
    reloads = []
    for p in trace['packets']:
        if p['checkpoint'] != 'reward':
            continue
        if p['opcode'] == 170 and field(p, 'guid') == guid:
            destroyed = p['received_after_ms']
        if p['opcode'] != 169:
            continue
        for obj in field(p, 'objects') or ():
            u = obj['value']
            if _field(u, 'guid') != guid:
                continue
            if (destroyed is None or _field(u, 'kind') != 3
                    or any(u.get(k) != opening[0].get(k) for k in ('object_type', 'movement', 'values'))):
                return
            reloads.append(p['received_after_ms'])
    if (len(reloads) == 1 and 22000 <= reloads[0] <= 23500
            and 12500 <= reloads[0] - destroyed <= 13500):
        yield 82, row_id('quest_end_scripts', 6301, row)


def _dwarf_reset(db, trace):
    keeper, _ = _opening_creature(trace, 7172, (16202, 16500, 500))
    dwarf, flags = _opening_object(trace, 170353, (16206, 16500, 500))
    if not keeper or not dwarf or flags != 32:
        return
    if [_field(u, "kind") for u in _updates(trace, "opening") if _field(u, "guid") == dwarf] not in ([2], [3]):
        return
    rows = db.execute('''
        SELECT s.rowid FROM gossip_menu_option o
        JOIN gossip_scripts s ON s.id = o.action_script_id
        JOIN gossip_menu m ON m.entry = o.menu_id
        JOIN gossip_menu n ON n.entry = o.action_menu_id
        JOIN gameobject_template g ON g.entry = s.target_param1
        WHERE o.menu_id = 575 AND o.id = 0 AND o.condition_id = 0 AND s.id = 575
          AND m.text_id = 1093 AND n.entry = 576 AND n.text_id = 1094
          AND s.command = 87 AND s.delay = 0 AND s.condition_id = 0 AND s.data_flags = 0
          AND s.target_type = 13 AND s.target_param2 = 10 AND g.entry = 170353
          AND g.type = 1 AND g.data2 = 1966080
          AND g.patch = (SELECT max(patch) FROM gameobject_template WHERE entry = g.entry AND patch <= 10)
    ''').fetchall()
    if len(rows) != 1:
        return
    # The reviewed steps take 1.75 seconds between choices, below the 30s reset.
    events = []
    for p in trace['packets']:
        cp = p['checkpoint']
        if cp == 'opening':
            continue
        if p['opcode'] == 381:
            if field(p, 'guid') != keeper:
                return
            if cp in ('page_11', 'dwarf', 'page_13', 'page_14', 'page_15', 'reset_dwarf'):
                events.append((cp, field(p, 'text_id')))
        if p['opcode'] == 533 and field(p, 'guid') == dwarf:
            events.append((cp, 'animation'))
        if p['opcode'] == 169:
            for obj in field(p, 'objects') or ():
                u = obj['value']
                if _field(u, 'guid') == dwarf:
                    v = _field(u, 'values', {})
                    events.append((cp, _field(u, 'kind'), _field(v, 'field_9'), _field(v, 'field_14')))
    if events == [('page_11', 1089), ('dwarf', 1090), ('dwarf', 0, 33, 0),
                  ('page_13', 1091), ('page_14', 1092), ('page_15', 1093),
                  ('reset_dwarf', 1094), ('reset_dwarf', 'animation'), ('reset_dwarf', 0, 0, 1)]:
        yield 87, row_id('gossip_scripts', 575, rows[0][0])


def _zamek(db, trace):
    guid, _ = _opening_creature(trace, 4709, (-6218, -3910, -60.5))
    if not guid or not any(p['checkpoint'] == 'reward' and p['opcode'] == 401
                           and field(p, 'entry') == 1191 for p in trace['packets']):
        return
    move = _waypoint(db, trace, 'reward', guid, 4709)
    run = any(p['checkpoint'] == 'reward' and p['opcode'] == 781
              and field(p, 'guid') == guid for p in trace['packets'])
    for command, script, row in db.execute('''
        SELECT s.command, s.id, s.rowid FROM quest_end_scripts s
        JOIN quest_template q ON q.CompleteScript = s.id
        JOIN creature_involvedrelation r ON r.quest = q.entry
        WHERE q.entry = 1191 AND r.id = 4709 AND 10 BETWEEN r.patch_min AND r.patch_max
          AND q.patch = (SELECT max(patch) FROM quest_template WHERE entry = 1191 AND patch <= 10)
          AND s.condition_id = 0 AND s.target_type = 0
          AND ((s.command = 25 AND s.datalong = 1 AND s.delay = 0)
            OR (s.command = 60 AND s.datalong = 2 AND s.dataint2 = 4709 AND s.delay = 1))
    '''):
        if (command == 25 and run) or (command == 60 and move):
            yield command, row_id('quest_end_scripts', script, row)


def quest_command_evidence(connection, trace):
    """Yield (command, row ID) pairs from these scenarios' Golden Traces."""
    header = trace['header']
    if not golden(trace):
        return
    witness = {
        'quest_aurora_book': ('quest_reward', _book),
        'quest_spectral_lockbox': ('quest_progress', _lockbox),
        'quest_tammra_sapling': ('quest_reward', _sapling),
        'eventai_mekkatorque_sound': ('creature_script_behavior', _mekkatorque),
        'quest_keeshan': ('quest_progress', _keeshan),
        'quest_dalin_projection': ('quest_progress', _projections),
        'quest_zamek': ('quest_reward', _zamek),
        'quest_creature_credit': ('quest_progress', _credit),
    }.get(header['scenario'])
    if witness:
        behavior, observe = witness
        if not header.get('character_guid') or header.get('behavior') != behavior:
            return
        rows = defaultdict(list)
        for command, row in observe(connection, trace):
            rows[command].append(row)
        for command, matches in rows.items():
            # The projection and lockbox each create two distinct objects.
            if len(matches) == (2 if command in (10, 76) else 1):
                for row in matches:
                    yield command, row
        return
    if header['scenario'] == 'quest_demon_seed_hall':
        yield from _facing_moves(connection, trace, 924, 3521, (255.0, -3696.0, 26.4771), 3)
    elif header['scenario'] == 'quest_cave_mushrooms_turn':
        yield from _facing_moves(connection, trace, 947, 3583, (15952.0, 16540.0, 200.0), 35)


def _keever_script(db, packets, subject, initial):
    # The five-second timer spans opening and idle. The same nested script
    # produces a unique line and a change to the main-hand virtual item.
    rows = db.execute('''
        SELECT s.id, s.rowid, t.id, t.rowid, b.male_text, b.language_id,
               g.rowid, i.display_id, i.class, i.subclass, i.material, i.inventory_type
        FROM creature_ai_events e
        JOIN creature_ai_scripts s ON s.id = e.action1_script
        JOIN generic_scripts t ON t.id = s.datalong
        JOIN broadcast_text b ON b.entry = t.dataint
        JOIN generic_scripts g ON g.id = t.id
        JOIN item_template i ON i.entry = g.dataint
        WHERE e.creature_id = 5734 AND e.event_type = 1 AND e.event_chance = 100
          AND e.event_param1 = 5000 AND e.event_param2 = 5000
          AND e.condition_id = 0 AND e.event_inverse_phase_mask = 0
          AND s.command = 39 AND s.dataint = 100 AND s.datalong2 = 0
          AND s.delay = 0 AND s.condition_id = 0 AND s.target_type = 0 AND s.data_flags = 0
          AND t.command = 0 AND t.datalong = 0 AND t.dataint2 = 0
          AND t.delay = 0 AND t.condition_id = 0 AND t.target_type = 0 AND t.data_flags = 0
          AND g.command = 19 AND g.datalong = 0 AND g.dataint = 2199
          AND g.delay = 0 AND g.condition_id = 0 AND g.target_type = 0 AND g.data_flags = 4
          AND i.patch = (SELECT max(patch) FROM item_template WHERE entry = i.entry AND patch <= 10)
    ''').fetchall()
    if len(rows) != 1:
        return
    script, start, nested, talk, line, language, equip, display, *info = rows[0]
    digest = sha256(line.encode()).hexdigest()
    spoken = False
    for p in packets:
        if p['checkpoint'] != 'idle':
            continue
        if (p['opcode'] == 150 and field(p, 'guid') == subject and field(p, 'target') == 0
                and field(p, 'kind') == 11 and field(p, 'language') == language
                and field(p, 'text') == digest):
            spoken = True
        if spoken and p['opcode'] == 169:
            for obj in field(p, 'objects') or ():
                unit = obj['value']
                values = unit.get('values', {}).get('value', {})
                if (unit.get('guid', {}).get('value') == subject
                        and unit_field(initial, 37) == unit_field(initial, 40) == 0
                        and unit_field(values, 37) == display
                        and unit_field(values, 40) == int.from_bytes(bytes(info), 'little')):
                    yield 39, row_id('creature_ai_scripts', script, start)
                    yield 0, row_id('generic_scripts', nested, talk)
                    yield 19, row_id('generic_scripts', nested, equip)
                    return


def _pamela_doll(db, trace, player):
    giver, _ = _opening_creature(trace, 10926, tuple(map(_wire_float, (1454, -3594.62, 86.95))))
    if not giver:
        return
    rows = db.execute('''
        SELECT s.id, s.rowid, g.guid, g.id, g.position_x, g.position_y, g.position_z,
               g.orientation, b.female_text
        FROM quest_template q
        JOIN creature_involvedrelation r ON r.quest = q.entry
        JOIN quest_end_scripts s ON s.id = q.CompleteScript
        JOIN gameobject g ON g.guid = s.datalong
        JOIN quest_end_scripts t ON t.id = s.id AND t.command = 0 AND t.delay = 1
        JOIN broadcast_text b ON b.entry = t.dataint
        WHERE q.entry = 5149 AND r.id = 10926 AND 10 BETWEEN r.patch_min AND r.patch_max
          AND q.patch = (SELECT max(patch) FROM quest_template WHERE entry = 5149 AND patch <= 10)
          AND s.command = 9 AND s.datalong2 = 20 AND s.delay = 0 AND s.condition_id = 0
          AND s.target_type = 0 AND s.data_flags = 0 AND g.map = 0
          AND g.spawntimesecsmin < 0 AND 10 BETWEEN g.patch_min AND g.patch_max
    ''').fetchall()
    if len(rows) != 1:
        return
    script, row, spawn, entry, x, y, z, angle, line = rows[0]
    guid = (0xF110 << 48) | (entry << 24) | spawn
    if guid in dict(opening_units(trace)):
        return
    rewarded = created = False
    for p in trace['packets']:
        if p['checkpoint'] != 'reward':
            continue
        if p['opcode'] == 401 and field(p, 'entry') == 5149:
            rewarded = True
        if rewarded and p['opcode'] == 169:
            for obj in field(p, 'objects') or ():
                unit = obj['value']
                if _field(unit, 'guid') != guid:
                    continue
                movement = _field(unit, 'movement', {})
                values = _field(unit, 'values', {})
                created = (_field(unit, 'kind') == 3 and _field(unit, 'object_type') == 5
                           and unit_field(values, 3) == entry
                           and unit_field(values, 0) == guid & 0xffffffff
                           and unit_field(values, 1) == guid >> 32
                           and _point(_field(movement, 'position', {})) == tuple(map(_wire_float, (x, y, z)))
                           and _field(movement, 'orientation') == _wire_float(angle))
        if (created and p['opcode'] == 150 and field(p, 'guid') == giver
                and field(p, 'kind') == 11 and field(p, 'target') == player
                and field(p, 'text') == sha256(line.encode()).hexdigest()):
            yield 9, row_id('quest_end_scripts', script, row)
            return


def linked_script_evidence(db, trace):
    header = trace['header']
    player = header.get('character_guid')
    scenario = header['scenario']
    if not golden(trace) or not player:
        return
    if scenario == 'quest_pamela_doll' and header.get('behavior') == 'quest_reward':
        yield from _pamela_doll(db, trace, player)
        return
    entry = {'eventai_keever': 5734, 'eventai_phase_lasher': 13196}.get(scenario)
    if not entry or header.get('behavior') != 'creature_script_behavior':
        return
    units = dict(opening_units(trace))
    subjects = [guid for guid in units if fixture_entry(guid, entry)]
    if player not in units or len(subjects) != 1:
        return
    subject, = subjects
    initial = units[subject]['values']['value']
    if unit_field(initial, 3) != entry or unit_field(initial, 22) <= 0:
        return
    if db.execute('''
        SELECT ai_name, script_name FROM creature_template
        WHERE entry = ? AND patch <= 10 ORDER BY patch DESC LIMIT 1
    ''', (entry,)).fetchone() != ('EventAI', ''):
        return
    if entry == 5734:
        yield from _keever_script(db, trace['packets'], subject, initial)
    else:
        yield from _phase_lasher(db, trace['packets'], subject, player)


def _phase_lasher(db, packets, subject, player):
    # Inverse mask 61 excludes phase zero and admits only one of phases 0..5.
    # The only unmasked phase increment is aggro. The random switch requires
    # phase one already and cannot occur before ten seconds in combat.
    rows = db.execute('''
        SELECT s.id, s.rowid, c.id, c.rowid
        FROM creature_ai_events a
        JOIN creature_ai_scripts s ON s.id = a.action1_script
        JOIN creature_ai_events r ON r.creature_id = a.creature_id
        JOIN creature_ai_scripts c ON c.id = r.action1_script
        WHERE a.creature_id = 13196 AND a.event_type = 4 AND a.event_chance = 100
          AND a.event_inverse_phase_mask = 0 AND a.condition_id = 0
          AND s.command = 44 AND s.datalong = 1 AND s.datalong2 = 1
          AND s.delay = 0 AND s.target_type = 0 AND s.data_flags = 0 AND s.condition_id = 0
          AND r.event_type = 9 AND r.event_inverse_phase_mask = 61
          AND r.event_chance = 100 AND r.condition_id = 0
          AND r.event_param1 = 0 AND r.event_param2 = 30
          AND c.command = 15 AND c.datalong = 17228 AND c.datalong2 = 0
          AND c.delay = 0 AND c.target_type = 1 AND c.data_flags = 8 AND c.condition_id = 0
    ''').fetchall()
    if len(rows) != 1:
        return
    phase, phase_row, volley, volley_row = rows[0]
    hit = aggro = started = False
    for p in packets:
        if p['checkpoint'] != 'pull':
            continue
        hit |= cast_hit(p, player, 13138, subject)
        aggro |= (hit and p['opcode'] == 323 and field(p, 'attacker') == subject
                  and field(p, 'victim') == player)
        started |= (aggro and p['opcode'] == 305 and field(p, 'caster') == subject
                    and field(p, 'spell') == 17228
                    and _field(field(p, 'targets') or {}, 'unit') == player)
        if (started and cast_hit(p, subject, 17228, player)
                and 0 <= p.get('received_after_ms', 10000) < 10000):
            yield 44, row_id('creature_ai_scripts', phase, phase_row)
            yield 15, row_id('creature_ai_scripts', volley, volley_row)
            return


def _combat_command(db, entry, event, params, command, value=0, percent=0):
    rows = db.execute("""
        SELECT s.id, s.rowid FROM creature_ai_events e
        JOIN creature_ai_scripts s ON s.id=e.action1_script
        WHERE e.creature_id=? AND e.event_type=? AND e.event_chance=100
          AND e.event_param1=? AND e.event_param2=? AND e.event_param3=? AND e.event_param4=?
          AND e.condition_id=0 AND e.event_inverse_phase_mask=0
          AND e.action2_script=0 AND e.action3_script=0
          AND s.command=? AND s.datalong=? AND s.datalong2=? AND s.x=0
          AND s.condition_id=0 AND s.delay=0 AND s.target_type=0 AND s.data_flags=0
    """, (entry, event, *params, command, value, percent)).fetchall()
    if len(rows) == 1:
        yield command, row_id('creature_ai_scripts', *rows[0])


def _single_hit(packet, caster, spell, victim):
    return cast_hit(packet, caster, spell, victim) and field(packet, 'misses') == []


def combat_command_evidence(db, trace):
    h = trace['header']
    player = h.get('character_guid')
    if not golden(trace) or h.get('behavior') != 'creature_script_behavior' or not player:
        return
    if h.get('scenario') not in ('eventai_bowman', 'eventai_allistarj_net'):
        return
    logins = [tuple(field(p, k) for k in ('map', 'x', 'y', 'z'))
              for p in trace['packets'] if p['checkpoint'] == 'opening' and p['opcode'] == 566]
    if logins != [(450, 16800, 14300, 500)]:
        return
    units = [g for g, unit in opening_units(trace) if _field(unit, 'object_type') == 3]
    if h['scenario'] == 'eventai_bowman':
        bow, values = _opening_creature(trace, 13358, (16855, 14300, 500))
        if (not bow or units != [bow] or _field(values, 'field_16') != player
                or not (_field(values, 'field_46', 0) & 0x80000)):
            return
        # Outside ordinary detection. The LOS event acquires the victim before
        # the creature spell list fires Shoot at its current target.
        if not db.execute("""
            SELECT 1 FROM creature_template c JOIN creature_spells s ON s.entry=c.spell_list_id
            WHERE c.entry=13358 AND c.ai_name='EventAI' AND c.detection_range=18
              AND s.spellId_1=22121 AND s.castTarget_1=1 AND s.probability_1=100
        """).fetchone():
            return
        shots = [p for p in trace['packets'] if p['checkpoint'] == 'opening'
                 and p['opcode'] in (305, 306) and field(p, 'caster') == bow]
        if (len(shots) == 2 and shots[0]['opcode'] == 305 and field(shots[0], 'spell') == 22121
                and _field(field(shots[0], 'targets') or {}, 'unit') == player
                and _single_hit(shots[1], bow, 22121, player)):
            yield from _combat_command(db, 13358, 10, (1, 79, 1000, 1000), 26)
    elif h['scenario'] == 'eventai_allistarj_net':
        mage, values = _opening_creature(trace, 7666, (16829.5, 14300, 500))
        if (not mage or units != [mage] or _field(values, 'field_22') != 100
                or _field(values, 'field_28') != 100):
            return
        if not db.execute("""
            SELECT 1 FROM spell_template s
            JOIN creature_template c ON c.entry=7666 AND c.patch=0
            JOIN creature_classlevelstats stats ON stats.class=c.unit_class AND stats.level=c.level_max
            WHERE c.level_min=c.level_max AND stats.health*c.health_multiplier=13782
              AND s.entry=26667 AND effect1=2
              AND effectBasePoints1=99999 AND effectDieSides1=1
        """).fetchone():
            return
        pull = [p for p in trace['packets'] if p['checkpoint'] == 'pull']
        if not any(_single_hit(p, player, 13138, mage) for p in pull):
            return
        # The default elite health rate gives 13,782 HP. The wire reports
        # percentages, so require a lethal hit before the 1% update.
        cast = damage = floor = False
        for p in trace['packets']:
            if p['checkpoint'] != 'trigger':
                continue
            if _single_hit(p, player, 26667, mage):
                cast = True
            elif (cast and p['opcode'] == 592 and field(p, 'spell') == 26667
                  and field(p, 'target') == mage and field(p, 'caster') == player
                  and (field(p, 'damage') or 0) > 50000 and field(p, 'school') == 0
                  and all(field(p, k) == 0 for k in ('absorbed', 'blocked', 'resisted'))):
                damage = True
            elif p['opcode'] == 169:
                for obj in field(p, 'objects') or ():
                    unit = obj['value']
                    if _field(unit, 'guid') != mage:
                        continue
                    v = _field(unit, 'values', {})
                    if 'field_22' in v:
                        if not damage or (_field(v, 'field_22'), _field(v, 'field_28')) != (1, 100):
                            return
                        floor = True
        if floor:
            yield from _combat_command(db, 7666, 11, (0, 0, 0, 0), 52, value=1)


def _opening_object(trace, entry, position):
    objects = []
    for guid, unit in opening_units(trace):
        values = _field(unit, 'values', {})
        movement = _field(unit, 'movement', {})
        if (guid >> 24 == (0xF110 << 24) | entry and _field(unit, 'object_type') == 5
                and _field(values, 'field_3') == entry and _field(values, 'field_14') == 1
                and _field(values, 'field_0') == guid & 0xffffffff
                and _field(values, 'field_1') == guid >> 32
                and _point(_field(movement, 'position', {})) == position):
            objects.append((guid, _field(values, 'field_9', 0)))
    return objects[0] if len(objects) == 1 else (None, None)


def ruul_door_evidence(db, trace):
    h = trace['header']
    if (not golden(trace) or h.get('scenario') != 'quest_ruul_door'
            or h.get('behavior') != 'quest_progress' or not h.get('character_guid')
            or h.get('scenario_sha256') != 'a560c028efbeedb3beb8c1b6613780e639a9f1d92b8e5ebce16b8007543ea91c'):
        return
    giver, _ = _opening_creature(trace, 12818, (3325, -772, 172))
    if not giver:
        return
    rows = db.execute('''
        SELECT s.id, s.rowid, g.guid, g.id, g.position_x, g.position_y, g.position_z
        FROM quest_template q
        JOIN creature_questrelation r ON r.quest = q.entry
        JOIN quest_start_scripts s ON s.id = q.StartScript
        JOIN gameobject g ON g.guid = s.datalong
        JOIN gameobject_template t ON t.entry = g.id
        WHERE q.entry = 6482 AND r.id = 12818 AND 10 BETWEEN r.patch_min AND r.patch_max
          AND q.patch = (SELECT max(patch) FROM quest_template WHERE entry = 6482 AND patch <= 10)
          AND s.id = 6482 AND s.command = 11 AND s.delay = 0 AND s.datalong2 = 30
          AND s.condition_id = 0 AND s.target_type = 0 AND s.data_flags = 0
          AND g.guid = 48166 AND g.id = 178147 AND g.map = 1 AND g.state = 1
          AND 10 BETWEEN g.patch_min AND g.patch_max AND t.type = 0 AND t.flags = 32
          AND t.patch = (SELECT max(patch) FROM gameobject_template WHERE entry = g.id AND patch <= 10)
    ''').fetchall()
    if len(rows) != 1:
        return
    script, row, spawn, entry, *coords = rows[0]
    cage, flags = _opening_object(trace, entry, tuple(map(_wire_float, coords)))
    if not cage or cage & 0xffffff != spawn or flags != 32:
        return
    accepted = False
    escort = False
    changes = []
    for obj in _updates(trace, 'accept'):
        guid = _field(obj, 'guid')
        values = _field(obj, 'values', {})
        if _field(obj, 'kind') == 0:
            if guid == h['character_guid'] and _field(values, 'field_198') == 6482:
                accepted = True
            if guid == giver and _field(values, 'field_147') == 0 and _field(values, 'field_35') == 33:
                escort = True
        if guid == cage:
            if not accepted or not escort:
                return
            changes.append((_field(obj, 'kind'), _field(values, 'field_9'), _field(values, 'field_14')))
    if changes == [(0, flags | 1, 0)]:
        yield 11, row_id('quest_start_scripts', script, row)


def hologram_evidence(db, trace):
    header = trace['header']
    if (header['scenario'] != 'gossip_holograms' or header.get('behavior') != 'gossip_menu'
            or not golden(trace) or not header.get('character_guid')
            # The reviewed dialogue timing rules out a 30-second automatic reset.
            or header.get('scenario_sha256') != '7f35c6fcb4263c3b1c49545401f9786ff51109534c74134fbfbc2f5e2c0527ae'):
        return
    keeper, _ = _opening_creature(trace, 7172, (16202, 16500, 500))
    trogg, tflags = _opening_object(trace, 142488, (16204, 16500, 500))
    dwarf, dflags = _opening_object(trace, 170353, (16206, 16500, 500))
    if not (keeper and trogg and dwarf) or tflags != 32 or dflags != 32:
        return
    rows = db.execute('''
        SELECT s.id, s.command, s.target_param1, s.rowid
        FROM gossip_menu_option o
        JOIN gossip_menu m ON m.entry = o.menu_id
        JOIN gossip_menu n ON n.entry = o.action_menu_id
        JOIN gossip_scripts s ON s.id = o.action_script_id
        JOIN gameobject_template g ON g.entry = s.target_param1
        WHERE o.id = 0 AND o.condition_id = 0 AND o.action_script_id = o.menu_id
          AND o.menu_id IN (569, 571) AND o.action_menu_id = o.menu_id + 1
          AND m.text_id = o.menu_id + 518 AND n.text_id = m.text_id + 1
          AND s.condition_id = 0 AND s.delay = 0 AND s.target_type = 13
          AND s.target_param2 = 10 AND s.data_flags = 0
          AND g.type = 1 AND g.flags = 0 AND g.data2 = 1966080
          AND g.patch = (SELECT max(patch) FROM gameobject_template WHERE entry = g.entry AND patch <= 10)
    ''').fetchall()
    keys = {(script, cmd, entry): row_id('gossip_scripts', script, row)
            for script, cmd, entry, row in rows}
    if len(keys) != len(rows):
        return
    # Both buttons reset automatically after 30 seconds. The switch is a
    # second scripted option only 1.05 seconds after the first activation.
    pages = []
    changes = []
    resets = []
    for packet in trace['packets']:
        step = packet['checkpoint']
        if packet['opcode'] == 381:
            if field(packet, 'guid') != keeper:
                return
            pages.append((step, field(packet, 'text_id')))
        if packet['opcode'] == 533:
            resets.append((step, field(packet, 'guid')))
        if packet['opcode'] != 169 or step == 'opening':
            continue
        for obj in field(packet, 'objects') or ():
            unit = obj['value']
            guid = _field(unit, 'guid')
            if guid not in (trogg, dwarf):
                continue
            values = _field(unit, 'values', {})
            if _field(unit, 'kind') != 0:
                return
            changes.append((step, guid, _field(values, 'field_9'), _field(values, 'field_14')))
    steps = ['hello', *(f'page_{i}' for i in range(2, 10)), 'trogg', 'page_11', 'dwarf']
    if pages != list(zip(steps, range(1079, 1091))) or resets != [('dwarf', trogg)]:
        return
    if (changes[:1] != [('trogg', trogg, tflags | 1, 0)] or len(changes) != 3
            or set(changes[1:]) != {('dwarf', trogg, 0, 1), ('dwarf', dwarf, dflags | 1, 0)}):
        return
    expected = ((569, 13, 142488), (571, 87, 142488), (571, 13, 170353))
    if all(key in keys for key in expected):
        for key in expected:
            yield key[1], keys[key]


def trace_evidence(connection, trace):
    yield from ruul_door_evidence(connection, trace)
    yield from hologram_evidence(connection, trace)
    yield from linked_script_evidence(connection, trace)
    yield from combat_command_evidence(connection, trace)
    yield from quest_command_evidence(connection, trace)
    yield from object_lifecycle_evidence(connection, trace)
    if not golden(trace):
        return
    yield from scripted_event_evidence(connection, trace)
    scenario = trace['header']['scenario']
    for _, command, _, script, row in event_commands(connection, trace):
        yield command, row_id('creature_ai_scripts', script, row)
    yield from creature_change_evidence(connection, trace)
    yield from pyrewood_evidence(connection, trace)
    if scenario == 'quest_lore_event':
        yield from lore_credit(connection, trace)
    elif (scenario == 'eventai_jarad_salute'
          and trace['header'].get('behavior') == 'creature_script_behavior'
          and trace['header'].get('character_guid')):
        yield from _jarad_salute(connection, trace)
    elif scenario == 'mount_flourish':
        yield from felsteed_cast(connection, trace)


def measure(connection, traces):
    users = defaultdict(set)
    for table in TABLES:
        for kind, script, row in connection.execute(f'SELECT command, id, rowid FROM {table}'):
            users[kind].add(row_id(table, script, row))

    covered = {}
    for trace in traces:
        for kind, row in trace_evidence(connection, trace):
            example = (trace['header']['scenario'], row)
            covered[kind] = min(example, covered.get(kind, example))

    return dict(users), covered, HANDLED & users.keys(), {
        kind: NAMES.get(kind, 'unknown') for kind in users
    }
