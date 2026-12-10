#!/usr/bin/env python3
"""Sort the per-creature behavior gaps of the Feature Ledger by where vmangos keeps that behavior.

`creature-behavior-ledger.py` listed each creature whose classic-db EventAI did something its
vmangos import does not. This script asks, for each creature and each missing kind, how vmangos
does that kind for that creature:

- bucket 0: through a source LyraCore already compiles (a script table LyraCore starts, or the
  creature's Spell List), so the Module already does it the vmangos way, unless the Compatibility
  Manifest refuses that script;
- bucket 1: through a source LyraCore does not read, or reads and refuses;
- bucket 2: in vmangos C++ (the template's script_name or ai_name, or a script that names the
  creature's entry);
- bucket 3: not at all, so classic-db had more than the Reference Server.

Buckets 1 and 2 stay in the Ledger as gaps. Buckets 0 and 3 move to `conformance/creature-behavior-
triage.md`. The script reads its input from both, so a second run reproduces the same files.
"""
import argparse
from collections import Counter, defaultdict
import csv
import hashlib
import json
from pathlib import Path
import re
import sqlite3
import urllib.request

VMANGOS_COMMIT = 'd9173eca3ea08dd985c52dabbcc826898d1d0b77'
WORLD_SOURCE_COMMIT = '464179081673cfd240f7ffe7f0daf96bca0b5a70'
PATCH = 10
# classic-db ACID, the EventAI the Ledger's gaps were compared from (classic-db cd0c426a).
CLASSIC_ACID_SHA256 = 'ef9102d714d720ed533c836474f75da113cc047f0effebb2dae64481d6263b1d'
FLEE_TEXT = 1150  # CREATURE_FLEE_TEXT, "%s attempts to run away in fear!"
ROOT = Path(__file__).resolve().parents[2]
LEDGER = ROOT / 'conformance/features/creatures/creature_world_behavior.toml'
TRIAGE = ROOT / 'conformance/creature-behavior-triage.md'
GAP_PATH = 'importer/src/world_import_creatures.rs'

# vmangos d9173eca src/game/Maps/ScriptCommands.h eScriptCommand, grouped by the Ledger's kinds.
COMMAND_KINDS = {
    'speech': {0},
    'despawn or emote': {1, 18, 28, 48},
    'presentation or state': {2, 4, 13, 14, 19, 21, 22, 23, 24, 27, 34, 35, 51, 81, 84, 86, 88},
    'movement or combat controls': {3, 20, 25, 26, 33, 42, 43, 49, 52, 59, 60, 67, 73, 77},
    'quest credit': {7, 8, 83},
    'summons': {10, 56},
    'casts': {15, 74},
    'threat': {29, 75},
    'encounter or AI notification': {37, 38, 61, 62, 63, 64, 65, 66, 69, 85},
    'phase or HP rules': {44, 45, 46},
    'flee or help': {47, 50, 72},
}
KIND_OF_COMMAND = {command: kind for kind, commands in COMMAND_KINDS.items() for command in commands}
START_SCRIPT, TEMP_SUMMON, CAST_SPELL, FLEE, START_SCRIPT_FOR_ALL = 39, 10, 15, 47, 68
# vmangos SpellDefines.h effects that summon a creature; a cast of such a spell is also a summon.
SUMMON_EFFECTS = {28, 41, 42, 56, 73, 74, 87, 88, 89, 90, 93, 97, 112}
# Script commands the Relay compiler does not translate (Ledger gaps "Script command 24/55").
UNTRANSLATED_COMMANDS = {24, 55}
# EventAI event types that read health: HP, TARGET_HP, FRIENDLY_HP.
HEALTH_EVENTS = {2, 12, 14}
# Script target types that find a creature: nearest by entry, by guid, random by entry.
BUDDY_BY_ENTRY, BUDDY_BY_GUID, BUDDY_RANDOM_BY_ENTRY = 10, 11, 28
SWAP_INITIAL, SWAP_FINAL = 0x1, 0x2
CF_MAIN_RANGED_SPELL = 0x8
STATIC_FLAG_CALLS_GUARDS = 0x08000000
EXTRA_FLAG_CAN_ASSIST = 0x00080000
# CreatureLinkingMgr.h and CreatureGroups.h flags, by kind.
LINKING_KINDS = {
    'flee or help': 0x0001 | 0x0002,
    'despawn or emote': 0x0010 | 0x0020 | 0x0100 | 0x1000 | 0x2000,
    'movement or combat controls': 0x0200 | 0x4000,
}
GROUP_KINDS = {
    'movement or combat controls': 0x001 | 0x004,
    'flee or help': 0x002,
}

# The script tables the Relay compiler compiles (docs/data-ingestion.md#script-tables); the
# EventAI tables compile too, but a kind found there was missing from the compiled plan.
READ_SCRIPT_TABLES = {
    'generic_scripts', 'quest_start_scripts', 'quest_end_scripts', 'gossip_scripts',
    'event_scripts', 'creature_movement_scripts', 'gameobject_scripts',
}
# Bucket 0 sources the importer refuses: (table, script id) -> reason, from the Compatibility
# Manifest of `--family creature-ai --world-profile full-world` at World Source 4641790 and importer
# 75c37906. Only scripts this triage would otherwise put in bucket 0 are listed. A script that
# nothing LyraCore imports starts (`no-...-starts-script`) never runs, so it counts as refused.
REFUSED_SCRIPTS = {
    ('creature_movement_scripts', 1): 'target:10:search-from-target',
    ('creature_movement_scripts', 135501): 'command:82:parameters',
    ('creature_movement_scripts', 135502): 'command:19:parameters',
    ('creature_movement_scripts', 147895): 'command:3:movement-options',
    ('creature_movement_scripts', 569701): 'command:19:parameters',
    ('creature_movement_scripts', 1067602): 'command:16:parameters',
    ('creature_movement_scripts', 7981501): 'command:79:parameters',
    ('creature_movement_scripts', 7981530): 'command:79:parameters',
    ('event_scripts', 8608): 'command:86:parameters',
    ('generic_scripts', 314): 'no-translated-event-starts-script',
    ('generic_scripts', 5897): 'command:48:parameters',
    ('generic_scripts', 6550): 'command:20:parameters',
    ('generic_scripts', 9467): 'command:3:coordinates-type',
    ('generic_scripts', 17952): 'command:63:parameters',
    ('generic_scripts', 20899): 'command:3:coordinates-type',
    ('generic_scripts', 20900): 'no-translated-event-starts-script',
    ('generic_scripts', 33821): 'command:63:parameters',
    ('generic_scripts', 33824): 'command:63:parameters',
    ('generic_scripts', 33827): 'command:63:parameters',
    ('generic_scripts', 33830): 'command:63:parameters',
    ('generic_scripts', 44400): 'condition:4403',
    ('generic_scripts', 44401): 'condition:4405',
    ('generic_scripts', 48188): 'command:63:parameters',
    ('generic_scripts', 48190): 'command:63:parameters',
    ('generic_scripts', 49594): 'command:63:parameters',
    ('generic_scripts', 52005): 'command:63:parameters',
    ('generic_scripts', 64803): 'target:22',
    ('generic_scripts', 132401): 'command:73:parameters',
    ('generic_scripts', 276703): 'target:22',
    ('generic_scripts', 336702): 'no-translated-event-starts-script',
    ('generic_scripts', 407201): 'no-translated-event-starts-script',
    ('generic_scripts', 442901): 'no-translated-event-starts-script',
    ('generic_scripts', 443001): 'no-translated-event-starts-script',
    ('generic_scripts', 567601): 'command:81:parameters',
    ('generic_scripts', 567602): 'command:81:parameters',
    ('generic_scripts', 567603): 'command:81:parameters',
    ('generic_scripts', 567701): 'command:81:parameters',
    ('generic_scripts', 567702): 'command:81:parameters',
    ('generic_scripts', 567703): 'command:81:parameters',
    ('generic_scripts', 1609301): 'command:4:flags',
    ('generic_scripts', 1609302): 'command:4:flags',
    ('generic_scripts', 1609303): 'command:4:flags',
    ('generic_scripts', 1609304): 'command:4:flags',
    ('generic_scripts', 1609305): 'command:4:flags',
    ('generic_scripts', 1609306): 'command:4:flags',
    ('gossip_scripts', 5709): 'command:84:parameters',
    ('gossip_scripts', 56002): 'command:14:source-kind',
    ('gossip_scripts', 197000): 'command:37:parameters',
    ('quest_end_scripts', 67): 'target:10:search-from-target',
    ('quest_end_scripts', 231): 'no-imported-row-starts-script',
    ('quest_end_scripts', 931): 'command:76:parameters',
    ('quest_end_scripts', 970): 'command:0:source-kind',
    ('quest_end_scripts', 1052): 'command:19:parameters',
    ('quest_end_scripts', 1059): 'command:20:parameters',
    ('quest_end_scripts', 1284): 'command:60:parameters',
    ('quest_end_scripts', 4129): 'command:4:flags',
    ('quest_end_scripts', 4144): 'command:20:parameters',
    ('quest_start_scripts', 74): 'target:10:search-from-target',
    ('quest_start_scripts', 96): 'command:60:parameters',
    ('quest_start_scripts', 5713): 'command:61:parameters',
}
# Creatures with an EventAI flee or cast the same manifest refuses (`eventai.command:47:parameters`,
# `eventai.command:15:parameters`), so the side effect of their command is not proved compiled.
EVENTAI_REFUSED_COMMANDS = {
    'flee or help': {14718},
    'casts': {
        642, 760, 1808, 1852, 2667, 2686, 2755, 3296, 3835, 3855, 3928, 4057, 4380, 4531,
        5271, 5450, 5451, 5452, 5453, 5454, 5471, 5717, 5846, 5953, 6213, 6218, 6329, 6559,
        7047, 7048, 7049, 7273, 7728, 7915, 8035, 8524, 8539, 8605, 8895, 8906, 8982, 9456,
        10078, 10182, 10200, 10318, 10319, 10373, 10381, 10495, 10498, 10664, 10948, 10949, 10950, 11357,
        11370, 11455, 11458, 11473, 11477, 11484, 11666, 11882, 12138, 12178, 12179, 12221, 12918, 14122,
        14304, 14306, 14434, 14502, 14697, 15195, 15230, 15277, 16101, 16102, 16141, 16150, 16286, 16298,
        16299, 16360, 16379, 16380, 16385, 16420, 16606,
    },
}
# Rest spells that hold no Aura in the Module (Ledger gap creatures.auras): unchanneled periodic
# triggers the importer turns into one instant trigger. Derived with the importer's rule for the
# full-world profile; it flags the gap's 91 templates and 58 addon rows.
UNHELD_AURAS = {
    184, 3825, 4048, 6498, 6523, 6718, 6820, 6821, 6823, 8327, 8328, 8434, 8713,
    9769, 11350, 11966, 12187, 12627, 12743, 13377, 15127, 16345, 16577, 17467, 18148, 18873,
    18968, 19226, 19230, 19483, 20556, 21130, 22391, 22638, 23184, 23245, 24310, 24983, 25818,
    26575, 27793, 27987, 28090, 28156, 28292, 28340, 28346, 28362, 28534, 28874, 29327, 29402,
}
UNREAD_SCRIPT_TABLES = {'spell_scripts', 'areatrigger_scripts', 'creature_spells_scripts'}
SCRIPT_TABLES = sorted(READ_SCRIPT_TABLES | UNREAD_SCRIPT_TABLES | {'creature_ai_scripts'})

BUCKETS = {
    0: 'LyraCore already reads the vmangos source',
    1: 'vmangos does it through a source LyraCore does not read or refuses',
    2: 'vmangos does it in C++',
    3: 'vmangos does not do it',
}

DESCRIPTION = re.compile(r'^Creature (\d+) (.*?): missing (.*?); (.*?)\.(?: Bucket \d: (?:[^.]|\.(?! ))*\.)? (.*)\.$')
TRIAGE_ROW = re.compile(r'^\| (\d+) \| (.*?) \| (.*?) \| (.*?) \| (.*?) \|')


def connect(path):
    connection = sqlite3.connect(path.resolve().as_uri() + '?mode=ro', uri=True)
    connection.row_factory = sqlite3.Row
    connection.execute('PRAGMA trusted_schema=OFF')
    connection.execute('PRAGMA query_only=ON')
    return connection


def latest(connection, table, key):
    """Rows of a patched table at the highest patch up to 10, per key."""
    chosen = {}
    for row in connection.execute(f'SELECT * FROM {table} WHERE patch <= ?', (PATCH,)):
        if row[key] not in chosen or chosen[row[key]]['patch'] < row['patch']:
            chosen[row[key]] = row
    return chosen


# ACID movement and combat control actions: auto-attack, combat movement, evade, ranged movement,
# zone pulse, invincibility, movement type, react state, waypoint pause, attack start, ranged mode,
# walk or run, immobilize and follow. A main ranged spell does what 21, 29 and 57 did.
CLASSIC_MOVEMENT_ACTIONS = {'20', '21', '24', '29', '38', '42', '48', '50', '51', '55', '57', '58', '61', '64'}
CLASSIC_RANGED_ACTIONS = {'21', '29', '57'}


def classic_profile(path):
    """Creatures whose classic-db EventAI a vmangos replacement fully covers.

    Returns the creatures that say nothing but the flee text and start no relay (ACID actions 1 and
    54 name text ids; 53 starts a relay whose text ACID does not hold), and the creatures whose only
    movement or combat controls are combat movement and ranged mode.
    """
    data = path.read_bytes()
    if hashlib.sha256(data).hexdigest() != CLASSIC_ACID_SHA256:
        raise SystemExit(f'{path} is not the pinned classic-db ACID')
    texts, relays, controls = defaultdict(set), set(), defaultdict(set)
    for line in data.decode('utf-8', errors='replace').splitlines():
        line = line.strip()
        if not line.startswith("('"):
            continue
        fields = next(csv.reader([line[1:line.rindex(')')]], quotechar="'", escapechar='\\', skipinitialspace=True))
        if len(fields) != 25:
            continue
        entry = int(fields[1])
        for action in (12, 16, 20):
            if fields[action] == '1':
                texts[entry] |= {int(value) for value in fields[action + 1:action + 4] if int(value)}
            elif fields[action] == '54':  # TEXT_NEW: a text id, then a target and a template
                texts[entry] |= {int(fields[action + 1])} - {0}
            elif fields[action] == '53':
                relays.add(entry)
            elif fields[action] in CLASSIC_MOVEMENT_ACTIONS:
                controls[entry].add(fields[action])
    flee_text_only = {entry for entry, ids in texts.items() if ids <= {FLEE_TEXT} and entry not in relays}
    ranged_only = {entry for entry, actions in controls.items() if actions <= CLASSIC_RANGED_ACTIONS and entry not in relays}
    return flee_text_only, ranged_only


def latest_spells(connection):
    """spell_template rows at the highest build up to 5875, per entry."""
    chosen = {}
    for row in connection.execute('SELECT entry, build, effect1, effect2, effect3 FROM spell_template WHERE build <= 5875'):
        if row['entry'] not in chosen or chosen[row['entry']]['build'] < row['build']:
            chosen[row['entry']] = row
    return chosen


class World:
    def __init__(self, connection, classic=(frozenset(), frozenset())):
        self.flee_text_only, self.ranged_only = classic
        self.templates = latest(connection, 'creature_template', 'entry')
        self.quests = latest(connection, 'quest_template', 'entry')
        # A spawn picks one of up to five entries, so its guid belongs to each of them.
        self.entries_of_guid = defaultdict(set)
        for row in connection.execute('SELECT * FROM creature WHERE patch_min <= ? AND ? <= patch_max AND (spawn_flags & 2) = 0', (PATCH, PATCH)):
            for column in ('id', 'id2', 'id3', 'id4', 'id5'):
                if row[column]:
                    self.entries_of_guid[row['guid']].add(row[column])
        self.summon_spells = set()
        for spell in latest_spells(connection).values():
            if {spell['effect1'], spell['effect2'], spell['effect3']} & SUMMON_EFFECTS:
                self.summon_spells.add(spell['entry'])
        self.scripts = {table: defaultdict(list) for table in SCRIPT_TABLES}
        for table in SCRIPT_TABLES:
            for row in connection.execute(f'SELECT * FROM {table} ORDER BY id, delay, priority'):
                self.scripts[table][row['id']].append(row)
        self.events = defaultdict(list)
        for row in connection.execute('SELECT * FROM creature_ai_events ORDER BY id'):
            self.events[row['creature_id']].append(row)
        self.spell_lists = {row['entry']: row for row in connection.execute('SELECT * FROM creature_spells')}
        self.movement = defaultdict(set)
        for row in connection.execute('SELECT id, script_id FROM creature_movement WHERE script_id != 0'):
            for entry in self.entries_of_guid.get(row['id'], ()):
                self.movement[entry].add(row['script_id'])
        for row in connection.execute('SELECT entry, script_id FROM creature_movement_template WHERE script_id != 0'):
            self.movement[row['entry']].add(row['script_id'])
        self.quest_relations = {}
        for table in ['creature_questrelation', 'creature_involvedrelation']:
            relation = defaultdict(set)
            for row in connection.execute(f'SELECT id, quest FROM {table} WHERE patch_min <= ? AND ? <= patch_max', (PATCH, PATCH)):
                relation[row['id']].add(row['quest'])
            self.quest_relations[table] = relation
        self.menus = defaultdict(list)
        for row in connection.execute('SELECT * FROM gossip_menu'):
            self.menus[row['entry']].append(('menu', row))
        for row in connection.execute('SELECT * FROM gossip_menu_option'):
            self.menus[row['menu_id']].append(('option', row))
        self.linking = defaultdict(list)
        for row in connection.execute('SELECT * FROM creature_linking'):
            for entry in self.entries_of_guid.get(row['guid'], ()):
                self.linking[entry].append(('creature_linking', row['guid'], row['flag']))
        for row in connection.execute('SELECT * FROM creature_linking_template'):
            self.linking[row['entry']].append(('creature_linking_template', row['entry'], row['flag']))
        self.addons = defaultdict(list)
        for guid, row in sorted(latest(connection, 'creature_addon', 'guid').items()):
            for entry in self.entries_of_guid.get(guid, ()):
                self.addons[entry].append(row)
        self.groups = defaultdict(list)
        for row in connection.execute('SELECT * FROM creature_groups'):
            for guid in {row['leader_guid'], row['member_guid']}:
                for entry in self.entries_of_guid.get(guid, ()):
                    self.groups[entry].append((row['leader_guid'], row['flags']))
        self.actions = self._actions()

    def buddy(self, row):
        if row['target_type'] in (BUDDY_BY_ENTRY, BUDDY_RANDOM_BY_ENTRY):
            return {row['target_param1']}
        if row['target_type'] == BUDDY_BY_GUID:
            return set(self.entries_of_guid.get(row['target_param1'], ()))
        return set()

    def kinds(self, row):
        """kind -> the kind of the command that does it as a side effect, or None."""
        result = {}
        if row['command'] in KIND_OF_COMMAND:
            result[KIND_OF_COMMAND[row['command']]] = None
        # Creature::DoFlee sends CREATURE_FLEE_TEXT, and a summon spell summons.
        if row['command'] == FLEE:
            result.setdefault('speech', 'flee or help')
        if row['command'] == CAST_SPELL and row['datalong'] in self.summon_spells:
            result.setdefault('summons', 'casts')
        return result

    def children(self, row, actors):
        """The generic scripts a command starts, each with the creatures it runs as."""
        if row['command'] == START_SCRIPT:
            for column in ('datalong', 'datalong2', 'datalong3', 'datalong4'):
                if row[column]:
                    yield row[column], actors
        elif row['command'] == TEMP_SUMMON and row['dataint2'] > 0:
            yield row['dataint2'], {row['datalong']}
        elif row['command'] == START_SCRIPT_FOR_ALL and row['datalong3']:
            yield row['datalong'], {row['datalong3']}

    def actors(self, row, sources):
        """The creatures a script command runs as, as Map::FindScriptFinalTargets picks them."""
        source, target = set(sources), set()
        if row['data_flags'] & SWAP_INITIAL:
            source, target = target, source
        if row['target_type']:
            target = self.buddy(row)
        if row['data_flags'] & SWAP_FINAL:
            source, target = target, source
        return source

    def _actions(self):
        """(entry, kind) -> {(root table, table, script id, command, side effect of)} for every command a creature runs."""
        found = defaultdict(set)
        starts = defaultdict(set)  # (table, id) -> {(source entry or None, root table)}
        for entry, events in self.events.items():
            for event in events:
                for slot in (1, 2, 3):
                    if event[f'action{slot}_script']:
                        starts[('creature_ai_scripts', event[f'action{slot}_script'])].add((entry, 'creature_ai_scripts'))
        for entry, scripts in self.movement.items():
            for script in scripts:
                starts[('creature_movement_scripts', script)].add((entry, 'creature_movement_scripts'))
        for table, column, script_table in [('creature_questrelation', 'StartScript', 'quest_start_scripts'), ('creature_involvedrelation', 'CompleteScript', 'quest_end_scripts')]:
            for entry, quests in self.quest_relations[table].items():
                for quest in quests:
                    if quest in self.quests and self.quests[quest][column]:
                        starts[(script_table, self.quests[quest][column])].add((entry, script_table))
        for entry, template in self.templates.items():
            seen, pending = set(), [template['gossip_menu_id']]
            while pending:
                menu = pending.pop()
                if not menu or menu in seen:
                    continue
                seen.add(menu)
                for kind, row in self.menus.get(menu, []):
                    script = row['script_id'] if kind == 'menu' else row['action_script_id']
                    if script:
                        starts[('gossip_scripts', script)].add((entry, 'gossip_scripts'))
                    if kind == 'option' and row['action_menu_id'] > 0:
                        pending.append(row['action_menu_id'])
            spell_list = self.spell_lists.get(template['spell_list_id'])
            if spell_list:
                for slot in range(1, 9):
                    if spell_list[f'spellId_{slot}'] and spell_list[f'scriptId_{slot}']:
                        starts[('creature_spells_scripts', spell_list[f'scriptId_{slot}'])].add((entry, 'creature_spells_scripts'))
                    if spell_list[f'spellId_{slot}'] in self.scripts['spell_scripts']:
                        starts[('spell_scripts', spell_list[f'spellId_{slot}'])].add((entry, 'spell_scripts'))
        # A script with no creature source can still run a command as a creature it finds.
        for table in SCRIPT_TABLES:
            for script in self.scripts[table]:
                starts[(table, script)].add((None, table))
        pending = list(starts)
        done = defaultdict(set)
        while pending:
            key = pending.pop()
            table, script = key
            new = starts[key] - done[key]
            done[key] |= new
            for row in self.scripts[table].get(script, []):
                for source, root in new:
                    actors = self.actors(row, {source} - {None})
                    for child_id, child_sources in self.children(row, actors):
                        child = ('generic_scripts', child_id)
                        if child_id in self.scripts['generic_scripts']:
                            for actor in child_sources or {None}:
                                if (actor, root) not in starts[child]:
                                    starts[child].add((actor, root))
                                    pending.append(child)
                    for kind, via in self.kinds(row).items():
                        for actor in actors:
                            found[(actor, kind)].add((root, table, script, row['command'], via))
        return found


def script_registry(source):
    """script_name -> (path, line, hooks) from every `->Name = "..."` registration in src/scripts."""
    registry = {}
    for path in sorted(source.rglob('*.cpp')):
        lines = path.read_text(errors='replace').splitlines()
        for index, line in enumerate(lines):
            match = re.search(r'(\w+)->Name\s*=\s*"([^"]+)"', line)
            if not match:
                continue
            hooks = []
            for following in lines[index + 1:index + 30]:
                if 'RegisterSelf' in following:
                    break
                hook = re.search(rf'{match[1]}->(\w+)\s*=\s*&?(\w+)', following)
                if hook:
                    hooks.append(hook[2])
            registry[match[2]] = (path.relative_to(source.parent.parent).as_posix(), index + 1, hooks)
    return registry


def entry_references(source):
    """entry -> [(path, line, symbol)] for C++ constants such as `NPC_FOO = 1234`, and for `case 1234:`
    labels of a `switch` on an entry (`switch (pCreature->GetEntry())`, `switch (npcEntry)`).
    """
    references = defaultdict(list)
    pattern = re.compile(r'\b((?:NPC|MOB|CREATURE|BOSS|ENTRY)_\w+)\s*=\s*(\d+)\b|\b(case)\s+(\d+)\s*:')
    for path in sorted(source.rglob('*')):
        if path.suffix not in ('.cpp', '.h'):
            continue
        on_entry = False
        for number, line in enumerate(path.read_text(errors='replace').splitlines(), 1):
            switch = re.search(r'\bswitch\s*\((.*)\)', line)
            if switch:
                on_entry = 'entry' in switch[1].lower()
            for match in pattern.finditer(line):
                if match[1]:
                    references[int(match[2])].append((path.relative_to(source.parent.parent).as_posix(), number, match[1]))
                elif on_entry:
                    references[int(match[4])].append((path.relative_to(source.parent.parent).as_posix(), number, f'case {match[4]}'))
    return references


# Engine AIs with behavior of their own; NullAI and BasicAI add none, so their data decides.
ENGINE_AI = {
    'GuardAI': ('src/game/AI/GuardAI.cpp', 'GuardAI'),
    'TotemAI': ('src/game/AI/TotemAI.cpp', 'TotemAI'),
    'CritterAI': ('src/game/AI/CritterAI.cpp', 'CritterAI'),
    'PetAI': ('src/game/AI/PetAI.cpp', 'PetAI'),
}


def fetch_scripts(cache):
    """Fetch src/scripts and src/game/AI at the pinned commit file by file; never a clone."""
    tree_path = cache / 'tree.json'
    if not tree_path.exists():
        cache.mkdir(parents=True, exist_ok=True)
        url = f'https://api.github.com/repos/vmangos/core/git/trees/{VMANGOS_COMMIT}?recursive=1'
        tree_path.write_bytes(urllib.request.urlopen(url, timeout=60).read())
    tree = json.loads(tree_path.read_text())
    if tree.get('truncated'):
        raise SystemExit('the vmangos tree listing is truncated')
    for item in tree['tree']:
        path = item['path']
        if item['type'] != 'blob' or not path.startswith(('src/scripts/', 'src/game/AI/')) or not path.endswith(('.cpp', '.h')):
            continue
        target = cache / 'src' / path
        if not target.exists():
            target.parent.mkdir(parents=True, exist_ok=True)
            url = f'https://raw.githubusercontent.com/vmangos/core/{VMANGOS_COMMIT}/{path}'
            target.write_bytes(urllib.request.urlopen(url, timeout=60).read())
    return cache / 'src' / 'src' / 'scripts'


def read_gaps():
    """entry -> name, missing kinds, cause, content, from the Ledger and the triage list."""
    gaps = {}

    def add(entry, name, kinds, cause, content):
        gap = gaps.setdefault(entry, {'name': name, 'kinds': set(), 'cause': cause, 'content': content})
        gap['kinds'] |= {kind.strip() for kind in kinds.split(',') if kind.strip()}

    text = LEDGER.read_text()
    for block in text.split('\n\n'):
        if block.startswith('[[known_gaps]]') and f'path = "{GAP_PATH}"' in block:
            description = re.search(r'^description = "(.*)"$', block, re.M)[1].replace('\\"', '"').replace('\\\\', '\\')
            match = DESCRIPTION.match(description)
            if match:
                add(int(match[1]), match[2], match[3], match[4], match[5])
    if TRIAGE.exists():
        for line in TRIAGE.read_text().splitlines():
            match = TRIAGE_ROW.match(line)
            if match:
                add(int(match[1]), *(field.replace('\\|', '|') for field in match.groups()[1:]))
    return gaps


def spells(auras):
    return {int(spell) for spell in (auras or '').split()}


def references_for(world, entry, kind, cause, missing):
    """(bucket, mechanism, references) for one missing kind of a creature without C++ AI."""
    unread, read = [], []
    for root, table, script, command, via in sorted(world.actions.get((entry, kind), ()), key=str):
        reference = f'{table} {script} command {command}'
        if via == 'flee or help' and entry not in world.flee_text_only:
            continue  # classic-db said more than the flee text, which vmangos does not say
        if root == 'creature_ai_scripts' and via and via not in missing and entry not in EVENTAI_REFUSED_COMMANDS[via]:
            # The command's own kind is in the compiled plan, so its side effect is too.
            read.append((f'EventAI {via} command', reference))
        elif root == 'creature_ai_scripts':
            unread.append(('EventAI rule LyraCore refuses', reference))
        elif root in UNREAD_SCRIPT_TABLES or table in UNREAD_SCRIPT_TABLES:
            unread.append((root, reference))
        elif command in UNTRANSLATED_COMMANDS:
            unread.append((f'script command {command}', reference))
        elif (table, script) in REFUSED_SCRIPTS:
            unread.append((f'{table} the importer refuses', f'{reference}, refused {REFUSED_SCRIPTS[(table, script)]}'))
        else:
            read.append((root, reference))
    if kind == 'phase or HP rules':
        for event in world.events.get(entry, []):
            if event['event_type'] in HEALTH_EVENTS or event['event_inverse_phase_mask']:
                unread.append(('EventAI rule LyraCore refuses', f'creature_ai_events {event["id"]}'))
    template = world.templates[entry]
    spell_list = world.spell_lists.get(template['spell_list_id'])
    for slot in range(1, 9) if spell_list else ():
        spell = spell_list[f'spellId_{slot}']
        if kind == 'movement or combat controls' and entry in world.ranged_only and spell and spell_list[f'castFlags_{slot}'] & CF_MAIN_RANGED_SPELL:
            read.append(('creature_spells main ranged spell', f'creature_spells {spell_list["entry"]} slot {slot}'))
        if kind == 'summons' and spell in world.summon_spells:
            read.append(('creature_spells summon spell', f'creature_spells {spell_list["entry"]} slot {slot} spell {spell}'))
    if kind == 'casts':
        if template['auras'] or template['spawn_spell_id']:
            reference = f'creature_template {entry} auras {template["auras"] or "-"} spawn_spell_id {template["spawn_spell_id"]}'
            if spells(template['auras']) & UNHELD_AURAS:
                unread.append(('creatures.auras rest spell holds no Aura', reference))
            else:
                read.append(('creature_template auras or spawn spell', reference))
        for addon in world.addons.get(entry, []):
            if addon['auras']:
                reference = f'creature_addon {addon["guid"]} auras {addon["auras"]}'
                if spells(addon['auras']) & UNHELD_AURAS:
                    unread.append(('creatures.auras rest spell holds no Aura', reference))
                else:
                    read.append(('creature_addon auras', reference))
    if kind == 'despawn or emote':
        for addon in world.addons.get(entry, []):
            if addon['stand_state'] or addon['emote_state']:
                read.append(('creature_addon stand or emote state', f'creature_addon {addon["guid"]} stand_state {addon["stand_state"]} emote_state {addon["emote_state"]}'))
    if kind == 'presentation or state':
        if template['mount_display_id']:
            read.append(('creature_template mount', f'creature_template {entry} mount_display_id {template["mount_display_id"]}'))
        for addon in world.addons.get(entry, []):
            if addon['mount_display_id'] or addon['sheath_state'] != 1 or addon['auras']:
                read.append(('creature_addon mount, sheath or auras', f'creature_addon {addon["guid"]}'))
            # Creature::LoadCreatureAddon: equipment_id -1 keeps the template's equipment.
            if addon['display_id'] or addon['equipment_id'] >= 0:
                unread.append(('creature_addon display or equipment', f'creature_addon {addon["guid"]} display_id {addon["display_id"]} equipment_id {addon["equipment_id"]}'))
    for table, key, flag in world.linking.get(entry, []):
        if flag & LINKING_KINDS.get(kind, 0):
            unread.append((table, f'{table} {key} flag {flag:#x}'))
    for leader, flags in world.groups.get(entry, []):
        if flags & GROUP_KINDS.get(kind, 0):
            unread.append(('creature_groups', f'creature_groups leader {leader} flags {flags:#x}'))
    if kind == 'flee or help':
        if template['static_flags1'] & STATIC_FLAG_CALLS_GUARDS:
            unread.append(('static flag CALLS_GUARDS', f'creature_template {entry} static_flags1'))
        if template['flags_extra'] & EXTRA_FLAG_CAN_ASSIST:
            unread.append(('extra flag CAN_ASSIST', f'creature_template {entry} flags_extra'))
    if unread:
        mechanisms = sorted({mechanism for mechanism, _ in unread})
        refusal = re.findall(r'`([^`]+)`', cause) if cause.startswith('Refused') else []
        references = sorted({reference for _, reference in unread})
        if refusal and 'EventAI rule LyraCore refuses' in mechanisms:
            references.append('refusal ' + ', '.join(refusal))
        return 1, mechanisms, references
    if read:
        return 0, sorted({mechanism for mechanism, _ in read}), sorted({reference for _, reference in read})
    return 3, [], []


def triage(world, registry, cpp_references, gaps):
    rows = []
    for entry in sorted(gaps):
        gap = gaps[entry]
        template = world.templates[entry]
        script_name = template['script_name']
        ai_name = template['ai_name']
        per_kind = {}
        path, line, hooks = registry.get(script_name, (None, None, [])) if script_name else (None, None, [])
        script_reference = f'{path}:{line} `{script_name}`' + (f' ({", ".join(hooks)})' if hooks else '')
        if path and any(hook.startswith('GetAI') for hook in hooks):
            for kind in gap['kinds']:
                per_kind[kind] = (2, ['C++ script_name'], [script_reference])
        elif not script_name and ai_name in ENGINE_AI:
            path, symbol = ENGINE_AI[ai_name]
            for kind in gap['kinds']:
                per_kind[kind] = (2, ['C++ ai_name'], [f'{path} `{symbol}`'])
        else:
            # EventAI, an AI that does nothing of its own, or a script without its own AI.
            for kind in gap['kinds']:
                bucket, mechanisms, references = references_for(world, entry, kind, gap['cause'], gap['kinds'])
                if bucket == 3 and path:
                    bucket, mechanisms, references = 2, ['C++ script_name hooks'], [script_reference]
                elif bucket == 3 and script_name:
                    bucket, mechanisms, references = 2, ['C++ script_name'], [f'script_name `{script_name}` (no registration in src/scripts)']
                elif bucket == 3 and entry in cpp_references:
                    bucket, mechanisms = 2, ['C++ names the entry']
                    references = [f'{path}:{line} `{symbol}`' for path, line, symbol in cpp_references[entry][:3]]
                per_kind[kind] = (bucket, mechanisms, references)
        rows.append((entry, gap, per_kind))
    return rows


def toml_string(text):
    return '"' + text.replace('\\', '\\\\').replace('"', '\\"') + '"'


def ledger_blocks(rows):
    blocks = []
    for entry, gap, per_kind in rows:
        for bucket in (1, 2):
            kinds = sorted(kind for kind, value in per_kind.items() if value[0] == bucket)
            if not kinds:
                continue
            mechanisms = sorted({m for kind in kinds for m in per_kind[kind][1]})
            references = []
            for kind in kinds:
                for reference in per_kind[kind][2]:
                    if reference not in references:
                        references.append(reference)
            description = f'Creature {entry} {gap["name"]}: missing {", ".join(kinds)}; {gap["cause"]}. Bucket {bucket}: {"; ".join(mechanisms)}. {gap["content"]}.'
            shown = references[:6] + ([f'{len(references) - 6} more'] if len(references) > 6 else [])
            evidence = (
                f'Bucket {bucket}, {", ".join(mechanisms)}: {"; ".join(shown)}. '
                f'importer/scripts/creature-behavior-triage.py; vmangos {VMANGOS_COMMIT}; World Source {WORLD_SOURCE_COMMIT}.'
            )
            blocks.append('\n'.join([
                '[[known_gaps]]',
                f'description = {toml_string(description)}',
                f'path = "{GAP_PATH}"',
                'symbol = "plan"',
                f'evidence = {toml_string(evidence)}',
            ]))
    return blocks


def write_ledger(rows):
    text = LEDGER.read_text()
    blocks = text.split('\n\n')
    kept, position = [], None
    for block in blocks:
        if block.startswith('[[known_gaps]]') and f'path = "{GAP_PATH}"' in block and DESCRIPTION.match(re.search(r'^description = "(.*)"$', block, re.M)[1]):
            if position is None:
                position = len(kept)
            continue
        kept.append(block)
    if position is None:
        position = next((index for index, block in enumerate(kept) if block.startswith('[[tests]]')), len(kept))
    kept[position:position] = ledger_blocks(rows)
    LEDGER.write_text('\n\n'.join(kept))


def counts(rows):
    by_bucket, by_kind, by_mechanism, creatures = Counter(), defaultdict(Counter), defaultdict(Counter), defaultdict(set)
    for entry, _, per_kind in rows:
        for kind, (bucket, mechanisms, _) in per_kind.items():
            by_bucket[bucket] += 1
            by_kind[kind][bucket] += 1
            creatures[bucket].add(entry)
            for mechanism in mechanisms:
                by_mechanism[bucket][mechanism] += 1
    return by_bucket, by_kind, by_mechanism, creatures


def cell(text):
    return text.replace('|', '\\|')


def write_triage(rows):
    by_bucket, by_kind, by_mechanism, creatures = counts(rows)
    out = [
        '# Creature behavior triage',
        '',
        'Generated by `importer/scripts/creature-behavior-triage.py` from the per-creature gaps of',
        '[`creature_world_behavior.toml`](features/creatures/creature_world_behavior.toml), World Source',
        f'`{WORLD_SOURCE_COMMIT}` at patch {PATCH} and vmangos C++ at `{VMANGOS_COMMIT}`. Each gap is a',
        'kind of behavior a creature had under classic-db EventAI and lacks after the vmangos port. The',
        'script sorts each creature and kind by how vmangos does that kind for that creature:',
        '',
    ]
    for bucket, label in BUCKETS.items():
        out.append(f'- **Bucket {bucket}**: {label}.')
    out += [
        '',
        'Buckets 1 and 2 stay in the Feature Ledger. Buckets 0 and 3 are listed here instead: bucket 0',
        'because the Module already does the vmangos version, bucket 3 because the Reference Server does',
        'not do it, so it is not a conformance gap.',
        '',
        'A creature whose `script_name` gives it a C++ AI (a `GetAI` hook), or whose `ai_name` is GuardAI,',
        'TotemAI, CritterAI or PetAI, is bucket 2 for every kind. Otherwise a kind is bucket 1 when vmangos',
        'EventAI does it but the compiled plan lacks it, or when a source LyraCore does not read does it:',
        '`spell_scripts`, `areatrigger_scripts`, `creature_spells_scripts`, `creature_linking`,',
        '`creature_linking_template`, `creature_groups`, script commands 24 and 55, a spawn\'s own display',
        'or equipment, static flag CALLS_GUARDS or extra flag CAN_ASSIST. It is bucket 0 when only a',
        'source LyraCore compiles does it: a script table LyraCore starts, the creature\'s Spell List (a',
        'main ranged spell for movement or combat controls, a summon spell for summons), its rest state,',
        'or an EventAI command whose own kind is in the compiled plan and does this kind as a side effect',
        '(a flee sends its flee text, a cast of a summon spell summons). A main ranged spell counts only',
        'when classic-db EventAI controlled nothing but combat movement and ranged mode, and the flee text',
        'only when classic-db said nothing else, by classic-db ACID at `cd0c426a`. A bucket 0 source that the',
        'importer refuses, by the Compatibility Manifest of a full-world creature-ai dry run, or a rest',
        'spell that holds no Aura (`creatures.auras`) is bucket 1 instead.',
        '',
        'A command counts for the creature it runs as, after `Map::FindScriptFinalTargets` swaps and finds',
        'its buddy. A script also starts from a summon (as the summoned creature) and from START_SCRIPT_FOR_ALL',
        'with an entry (as that entry). A spawn counts for each of its up to five entries. A kind that no',
        'data source gives is bucket 2 when the creature has a `script_name` with other hooks, or when',
        'vmangos C++ names the entry in a constant such as `NPC_FOO = 1234` or a `case 1234:` label of a',
        '`switch` on an entry, and',
        'bucket 3 otherwise. Kinds compare coarse categories: a bucket 0 source may act at another moment',
        'or say other text than classic-db did.',
        '',
        '## Counts',
        '',
        f'{len(rows)} creatures, {sum(by_bucket.values())} creature kinds.',
        '',
        '| Bucket | Creature kinds | Creatures |',
        '| ---: | ---: | ---: |',
    ]
    for bucket in BUCKETS:
        out.append(f'| {bucket} | {by_bucket[bucket]} | {len(creatures[bucket])} |')
    out += ['', '| Missing kind | Bucket 0 | Bucket 1 | Bucket 2 | Bucket 3 |', '| --- | ---: | ---: | ---: | ---: |']
    for kind in sorted(by_kind, key=lambda kind: -sum(by_kind[kind].values())):
        out.append(f'| {kind} | ' + ' | '.join(str(by_kind[kind][bucket]) for bucket in BUCKETS) + ' |')
    out += ['', 'Creature kinds per mechanism; a kind with several mechanisms counts under each.', '', '| Bucket | Mechanism | Creature kinds |', '| ---: | --- | ---: |']
    for bucket in BUCKETS:
        for mechanism, count in sorted(by_mechanism[bucket].items(), key=lambda item: (-item[1], item[0])):
            out.append(f'| {bucket} | {mechanism} | {count} |')
    for bucket, title, note in [
        (3, 'Classic-db had more (bucket 3)', 'Ruling (2026-12-10): these are not conformance gaps, because the Reference Server does not do them either. The list stays as optional content to author later; a single creature can still be picked from it.'),
        (0, 'Already read (bucket 0)', 'vmangos does these kinds through a source LyraCore compiles. The References column names it.'),
    ]:
        out += ['', f'## {title}', '', note, '', '| Entry | Name | Missing | Cause | Content |' + ('' if bucket == 3 else ' References |'), '| ---: | --- | --- | --- | --- |' + ('' if bucket == 3 else ' --- |')]
        for entry, gap, per_kind in rows:
            kinds = sorted(kind for kind, value in per_kind.items() if value[0] == bucket)
            if not kinds:
                continue
            row = f'| {entry} | {cell(gap["name"])} | {", ".join(kinds)} | {cell(gap["cause"])} | {cell(gap["content"])} |'
            if bucket == 0:
                row += f' {cell("; ".join(sorted({r for kind in kinds for r in per_kind[kind][2]})[:4]))} |'
            out.append(row)
    TRIAGE.write_text('\n'.join(out) + '\n')
    return by_bucket, by_kind, by_mechanism, creatures


def main():
    parser = argparse.ArgumentParser(description='Sort the per-creature behavior gaps by their vmangos source.')
    parser.add_argument('sqlite', type=Path, help=f'World Source SQLite at {WORLD_SOURCE_COMMIT}')
    parser.add_argument('acid', type=Path, help='classic-db ACID/acid_classic.sql at classic-db cd0c426a')
    parser.add_argument('--vmangos-cache', type=Path, default=Path.home() / '.cache/lyracore/vmangos-src' / VMANGOS_COMMIT)
    parser.add_argument('--check', action='store_true', help='fail when the files would change')
    args = parser.parse_args()
    scripts = fetch_scripts(args.vmangos_cache)
    registry = script_registry(scripts)
    cpp_references = entry_references(scripts)
    gaps = read_gaps()
    connection = connect(args.sqlite)
    world = World(connection, classic_profile(args.acid))
    rows = triage(world, registry, cpp_references, gaps)
    before = (LEDGER.read_text(), TRIAGE.read_text() if TRIAGE.exists() else '')
    write_ledger(rows)
    by_bucket, by_kind, by_mechanism, creatures = write_triage(rows)
    after = (LEDGER.read_text(), TRIAGE.read_text())
    print(f'{len(rows)} creatures; ' + '; '.join(f'bucket {b}: {by_bucket[b]} kinds, {len(creatures[b])} creatures' for b in BUCKETS))
    if args.check and before != after:
        LEDGER.write_text(before[0])
        if before[1]:
            TRIAGE.write_text(before[1])
        else:
            TRIAGE.unlink()
        raise SystemExit('the triage files are out of date')


if __name__ == '__main__':
    main()
