"""Database script command breadth in the patch-10 World Source."""

from collections import defaultdict

from ai_breadth import field, golden, wave_evidence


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


def trace_evidence(connection, trace):
    if not golden(trace):
        return
    scenario = trace['header']['scenario']
    if scenario == 'creature_script_behavior':
        wave = wave_evidence(connection, trace)
        if wave:
            _, script, row = wave
            yield 0, row_id('creature_ai_scripts', script, row)
    elif scenario == 'quest_lore_event':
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
