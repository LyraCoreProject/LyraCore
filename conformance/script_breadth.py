"""Database script command breadth in the patch-10 World Source."""

from collections import defaultdict
from struct import pack, unpack

from ai_breadth import event_commands, field, fixture_entry, golden, opening_units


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
    0, 1, 2, 4, 7, 8, 10, 14, 15, 18, 22, 23, 25, 26, 28, 33, 37, 39, 42, 43, 44,
    45, 46, 47, 49, 50, 51, 52, 56, 59,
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


def trace_evidence(connection, trace):
    yield from quest_command_evidence(connection, trace)
    if not golden(trace):
        return
    scenario = trace['header']['scenario']
    for _, command, _, script, row in event_commands(connection, trace):
        yield command, row_id('creature_ai_scripts', script, row)
    if scenario == 'quest_lore_event':
        yield from lore_credit(connection, trace)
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
