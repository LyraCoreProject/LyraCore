#!/usr/bin/env python3
"""Sort the per-creature behavior gaps of the Feature Ledger by where vmangos keeps that behavior.

`creature-behavior-ledger.py` listed each creature whose classic-db EventAI did something its
vmangos import does not. This script asks, for each creature and each missing kind, how vmangos
does that kind for that creature:

- bucket 0: through a source LyraCore already compiles (an EventAI rule, a script table LyraCore
  starts, or the creature's Spell List), so the Module already does it the vmangos way;
- bucket 1: through a source LyraCore does not read, or reads and refuses;
- bucket 2: in vmangos C++ (the template's script_name or ai_name, or a script that names the
  creature's entry);
- bucket 3: not at all, so classic-db had more than the Reference Server.

Buckets 1 and 2 stay in the Ledger as gaps. Buckets 0 and 3 move to `conformance/creature-behavior-
triage.md`. The script reads its input from both, so a second run reproduces the same files.

What the importer refuses comes from `creature-behavior-refusals.json`, a digest of the Compatibility
Manifests of the `creature-ai` and `creatures` families. After an importer change, run both dry runs
with `--world-profile full-world`, keep their stderr, and pass both files to `--refresh-refusals`.
The gaps the change fixes then leave the Ledger.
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
    'presentation or state': {2, 4, 12, 13, 14, 19, 21, 22, 23, 24, 27, 34, 35, 51, 81, 84, 86, 87, 88},
    'movement or combat controls': {3, 20, 25, 26, 33, 42, 43, 49, 52, 59, 60, 67, 73, 77},
    'quest credit': {7, 8, 83},
    'summons': {10, 56},
    'casts': {15, 74},
    'threat': {29, 75},
    'encounter or AI notification': {37, 38, 61, 62, 63, 64, 65, 66, 69, 85},
    'script termination': {32},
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
    'event_scripts', 'creature_movement_scripts', 'gameobject_scripts', 'areatrigger_scripts',
}
# What the importer refuses, from its Compatibility Manifest; `--refresh-refusals` rewrites it.
REFUSALS = Path(__file__).resolve().with_name('creature-behavior-refusals.json')
REFUSAL_FINDINGS = ('creatures.auras', 'creatures.addon-display', 'creatures.addon-equipment')
EVENTAI_DEBUG_ONLY = 0x10  # EFLAG_DEBUG_ONLY; the importer leaves these rules out, like a release vmangos.
MANIFEST_HEADING = 'World Source Compatibility Manifest'
# The two causes `creature-behavior-ledger.py` gives a creature that has vmangos EventAI.
REFUSED_CAUSE = 'Refused translation: '
NO_EVENTAI_CAUSE = 'No vmangos EventAI for the missing behavior categories'
UNREAD_SCRIPT_TABLES = {'spell_scripts', 'creature_spells_scripts'}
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


def read_manifest(text):
    """The family manifests of an importer dry run: its JSON, or its whole stderr."""
    if MANIFEST_HEADING in text:
        text = text[text.index(MANIFEST_HEADING) + len(MANIFEST_HEADING):]
    return json.JSONDecoder().raw_decode(text.lstrip())[0]


def refusals_from_manifests(manifests):
    """The refusals this triage reads, from the creature-ai and creatures family manifests."""
    families = {manifest['family']: manifest for manifest in manifests}
    missing = {'creature-ai', 'creatures'} - set(families)
    if missing:
        raise SystemExit(f'the manifests lack the {", ".join(sorted(missing))} family')
    ai, creatures = families['creature-ai'], families['creatures']
    rules = {}
    for finding in ai['findings']:
        for source in finding['source_ids']:
            rule, entry = re.fullmatch(r'event:(\d+):creature:(\d+)', source).groups()
            rules[rule] = [int(entry), finding['code']]
    scripts = {
        table: {str(script['id']): re.sub(r'^script:\d+:', '', script['reason']) for script in report['unsupported']}
        for table, report in ai['scripts'].items()
    }
    findings = {finding['code']: finding['source_ids'] for finding in creatures['findings'] if finding['code'] in REFUSAL_FINDINGS}
    return {
        'eventai_rule_counts': {key: ai['counts'][key] for key in ('source_rules', 'emitted_rules', 'excluded_rules', 'dropped_rules')},
        'eventai_refused_rules': rules,
        'refused_scripts': scripts,
        'creatures_findings': {code: findings.get(code, []) for code in REFUSAL_FINDINGS},
    }


def encode_refusals(value, depth=0):
    """JSON with one line per refused rule, script or finding source."""
    indent = ' ' * (depth + 1)
    if isinstance(value, dict) and value:
        keys = sorted(value, key=lambda key: (0, int(key)) if key.isdigit() else (1, key))
        items = [f'{indent}{json.dumps(key)}: {encode_refusals(value[key], depth + 1)}' for key in keys]
        return '{\n' + ',\n'.join(items) + '\n' + ' ' * depth + '}'
    if isinstance(value, list) and len(value) > 2:
        return '[\n' + ',\n'.join(indent + json.dumps(item) for item in value) + '\n' + ' ' * depth + ']'
    return json.dumps(value)


class Refusals:
    """What the importer refuses, by the committed digest of its Compatibility Manifest."""

    def __init__(self, data):
        self.rule_counts = data['eventai_rule_counts']
        self.rules = {int(rule): (entry, code) for rule, (entry, code) in data['eventai_refused_rules'].items()}
        self.scripts = {(table, int(script)): reason for table, scripts in data['refused_scripts'].items() for script, reason in scripts.items()}
        self.findings = {code: set(ids) for code, ids in data['creatures_findings'].items()}

    @classmethod
    def load(cls, path=REFUSALS):
        return cls(json.loads(path.read_text()))

    def check(self, source_rules, run_rules):
        """Fail unless this SQLite gives the manifest's rule counts, so the rule ids line up."""
        counts = self.rule_counts
        ours = (source_rules, source_rules - len(run_rules), len(run_rules - set(self.rules)))
        theirs = (counts['source_rules'], counts['excluded_rules'], counts['emitted_rules'])
        if ours != theirs or not set(self.rules) <= run_rules:
            raise SystemExit(f'{REFUSALS.name} does not match this World Source; rerun --refresh-refusals')


class World:
    def __init__(self, connection, refusals, classic=(frozenset(), frozenset())):
        self.flee_text_only, self.ranged_only = classic
        self.refusals = refusals
        self.templates = latest(connection, 'creature_template', 'entry')
        self.quests = latest(connection, 'quest_template', 'entry')
        # A spawn picks one of up to five entries, so its guid belongs to each of them.
        self.entries_of_guid = defaultdict(set)
        spawn_maps = {}
        for row in connection.execute('SELECT * FROM creature WHERE patch_min <= ? AND ? <= patch_max AND (spawn_flags & 2) = 0', (PATCH, PATCH)):
            spawn_maps[row['guid']] = row['map']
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
        # The rules vmangos and the importer run: an EventAI creature's, except debug-only ones.
        self.run_rules = {
            event['id'] for entry, events in self.events.items() for event in events
            if entry in self.templates and self.templates[entry]['ai_name'] == 'EventAI' and not event['event_flags'] & EVENTAI_DEBUG_ONLY
        }
        refusals.check(sum(map(len, self.events.values())), self.run_rules)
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
        group_rows = list(connection.execute('SELECT * FROM creature_groups'))
        leaders = {
            row['leader_guid'] for row in group_rows
            if row['leader_guid'] != row['member_guid'] and row['leader_guid'] in spawn_maps
            and spawn_maps[row['leader_guid']] == spawn_maps.get(row['member_guid'])
        }
        for row in group_rows:
            leader, member = row['leader_guid'], row['member_guid']
            # Match formations() and CreatureGroup::AddMember. A self row
            # contributes no options, even when the leader is retained.
            if leader == member and leader in leaders:
                continue
            retained = leader in leaders and spawn_maps[leader] == spawn_maps.get(member)
            for guid in {leader, member}:
                for entry in self.entries_of_guid.get(guid, ()):
                    self.groups[entry].append((leader, row['flags'], retained))
        self.actions = self._actions()

    def rule(self, rule):
        """'refused', 'compiled', or None for an EventAI rule that neither vmangos nor the importer runs."""
        if rule not in self.run_rules:
            return None
        return 'refused' if rule in self.refusals.rules else 'compiled'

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
        """(entry, kind) -> {(root table, EventAI rule, table, script id, command, side effect of)} for every command a creature runs."""
        found = defaultdict(set)
        starts = defaultdict(set)  # (table, id) -> {(source entry or None, root table, EventAI rule or None)}
        for entry, events in self.events.items():
            for event in events:
                for slot in (1, 2, 3):
                    if event[f'action{slot}_script']:
                        starts[('creature_ai_scripts', event[f'action{slot}_script'])].add((entry, 'creature_ai_scripts', event['id']))
        for entry, scripts in self.movement.items():
            for script in scripts:
                starts[('creature_movement_scripts', script)].add((entry, 'creature_movement_scripts', None))
        for table, column, script_table in [('creature_questrelation', 'StartScript', 'quest_start_scripts'), ('creature_involvedrelation', 'CompleteScript', 'quest_end_scripts')]:
            for entry, quests in self.quest_relations[table].items():
                for quest in quests:
                    if quest in self.quests and self.quests[quest][column]:
                        starts[(script_table, self.quests[quest][column])].add((entry, script_table, None))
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
                        starts[('gossip_scripts', script)].add((entry, 'gossip_scripts', None))
                    if kind == 'option' and row['action_menu_id'] > 0:
                        pending.append(row['action_menu_id'])
            spell_list = self.spell_lists.get(template['spell_list_id'])
            if spell_list:
                for slot in range(1, 9):
                    if spell_list[f'spellId_{slot}'] and spell_list[f'scriptId_{slot}']:
                        starts[('creature_spells_scripts', spell_list[f'scriptId_{slot}'])].add((entry, 'creature_spells_scripts', None))
                    if spell_list[f'spellId_{slot}'] in self.scripts['spell_scripts']:
                        starts[('spell_scripts', spell_list[f'spellId_{slot}'])].add((entry, 'spell_scripts', None))
        # A script with no creature source can still run a command as a creature it finds.
        for table in SCRIPT_TABLES:
            for script in self.scripts[table]:
                starts[(table, script)].add((None, table, None))
        pending = list(starts)
        done = defaultdict(set)
        while pending:
            key = pending.pop()
            table, script = key
            new = starts[key] - done[key]
            done[key] |= new
            for row in self.scripts[table].get(script, []):
                for source, root, rule in new:
                    actors = self.actors(row, {source} - {None})
                    for child_id, child_sources in self.children(row, actors):
                        child = ('generic_scripts', child_id)
                        if child_id in self.scripts['generic_scripts']:
                            for actor in child_sources or {None}:
                                if (actor, root, rule) not in starts[child]:
                                    starts[child].add((actor, root, rule))
                                    pending.append(child)
                    for kind, via in self.kinds(row).items():
                        for actor in actors:
                            found[(actor, kind)].add((root, rule, table, script, row['command'], via))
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


def eventai_rule(world, rule, reference, read, unread, via=None):
    """Sort one EventAI rule by the manifest: refused, compiled, or not run at all."""
    state = world.rule(rule)
    if state == 'refused':
        unread.append(('EventAI rule LyraCore refuses', f'{reference}, refused {world.refusals.rules[rule][1]}'))
    elif state == 'compiled':
        read.append((f'EventAI {via} command' if via else 'EventAI rule LyraCore compiles', reference))


def references_for(world, entry, kind):
    """(bucket, mechanism, references) for one missing kind of a creature without C++ AI."""
    unread, read = [], []
    for root, rule, table, script, command, via in sorted(world.actions.get((entry, kind), ()), key=str):
        reference = f'{table} {script} command {command}'
        if via == 'flee or help' and entry not in world.flee_text_only:
            continue  # classic-db said more than the flee text, which vmangos does not say
        if root == 'creature_ai_scripts':
            # A compiled rule compiles each command, with its side effect (flee text, summon).
            eventai_rule(world, rule, f'{reference}, rule {rule}', read, unread, via)
        elif root in UNREAD_SCRIPT_TABLES or table in UNREAD_SCRIPT_TABLES:
            unread.append((root, reference))
        elif command in UNTRANSLATED_COMMANDS:
            unread.append((f'script command {command}', reference))
        elif (table, script) in world.refusals.scripts:
            unread.append((f'{table} the importer refuses', f'{reference}, refused {world.refusals.scripts[(table, script)]}'))
        else:
            read.append((root, reference))
    if kind == 'phase or HP rules':
        for event in world.events.get(entry, []):
            if event['event_type'] in HEALTH_EVENTS or event['event_inverse_phase_mask']:
                eventai_rule(world, event['id'], f'creature_ai_events {event["id"]}', read, unread)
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
            if f'creature_template:{entry}' in world.refusals.findings['creatures.auras']:
                unread.append(('creatures.auras rest spell holds no Aura', reference))
            else:
                read.append(('creature_template auras or spawn spell', reference))
        for addon in world.addons.get(entry, []):
            if addon['auras']:
                reference = f'creature_addon {addon["guid"]} auras {addon["auras"]}'
                if f'creature_addon:{addon["guid"]}' in world.refusals.findings['creatures.auras']:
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
            if any(str(addon['guid']) in world.refusals.findings[code] for code in ('creatures.addon-display', 'creatures.addon-equipment')):
                unread.append(('creature_addon display or equipment', f'creature_addon {addon["guid"]} display_id {addon["display_id"]} equipment_id {addon["equipment_id"]}'))
    for table, key, flag in world.linking.get(entry, []):
        if flag & LINKING_KINDS.get(kind, 0):
            unread.append((table, f'{table} {key} flag {flag:#x}'))
    for leader, flags, retained in world.groups.get(entry, []):
        if flags & GROUP_KINDS.get(kind, 0):
            bucket = read if retained and kind == 'movement or combat controls' else unread
            bucket.append(('creature_groups', f'creature_groups leader {leader} flags {flags:#x}'))
    if kind == 'flee or help':
        if template['static_flags1'] & STATIC_FLAG_CALLS_GUARDS:
            unread.append(('static flag CALLS_GUARDS', f'creature_template {entry} static_flags1'))
        if template['flags_extra'] & EXTRA_FLAG_CAN_ASSIST:
            unread.append(('extra flag CAN_ASSIST', f'creature_template {entry} flags_extra'))
    if unread:
        mechanisms = sorted({mechanism for mechanism, _ in unread})
        return 1, mechanisms, sorted({reference for _, reference in unread})
    if read:
        return 0, sorted({mechanism for mechanism, _ in read}), sorted({reference for _, reference in read})
    return 3, [], []


def refresh_causes(gaps, rules):
    """A cause that reports refused translations names the ones the manifest still has."""
    refused = defaultdict(set)
    for entry, code in rules.values():
        refused[entry].add(code)
    for entry, gap in gaps.items():
        if gap['cause'].startswith(REFUSED_CAUSE) or gap['cause'] == NO_EVENTAI_CAUSE:
            codes = ', '.join(f'`{code}`' for code in sorted(refused[entry]))
            gap['cause'] = REFUSED_CAUSE + codes if codes else NO_EVENTAI_CAUSE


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
                bucket, mechanisms, references = references_for(world, entry, kind)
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
        'TotemAI, CritterAI or PetAI, is bucket 2 for every kind. Otherwise a kind is bucket 1 when an',
        'EventAI rule that does it is refused, or when a source LyraCore does not read does it:',
        '`spell_scripts`, `creature_spells_scripts`, `creature_linking`,',
        '`creature_linking_template`, group assistance or unretained groups, script commands 24 and 55, a spawn\'s own display',
        'or equipment, static flag CALLS_GUARDS or extra flag CAN_ASSIST. It is bucket 0 when only a',
        'source LyraCore compiles does it: an EventAI rule the importer compiles, a script table LyraCore',
        'starts, the creature\'s Spell List (a main ranged spell for movement or combat controls, a summon',
        'spell for summons), formation movement, shared evade or its rest state. A compiled rule also does the side effects of its commands',
        '(a flee sends its flee text, a cast of a summon spell summons). A main ranged spell counts only',
        'when classic-db EventAI controlled nothing but combat movement and ranged mode, and the flee text',
        'only when classic-db said nothing else, by classic-db ACID at `cd0c426a`. The refusals come from',
        'the Compatibility Manifests of full-world `creature-ai` and `creatures` dry runs, digested in',
        '`importer/scripts/creature-behavior-refusals.json`: refused EventAI rules and scripts, rest auras',
        'the Module cannot hold (`creatures.auras`), and spawn display or equipment. An EventAI rule of a',
        'creature whose `ai_name` is not EventAI, or a debug-only rule, runs in neither a release vmangos',
        'nor LyraCore and counts for no bucket.',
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
    parser.add_argument(
        '--refresh-refusals', type=Path, nargs='+', metavar='MANIFEST',
        help=f'rewrite {REFUSALS.name} from the creature-ai and creatures dry runs: '
        'the manifest JSON, or the whole stderr of `lyracore-importer --dump <sqlite> --source-sha <sha> '
        '--family <family> --world-profile full-world`',
    )
    args = parser.parse_args()
    files = [LEDGER, TRIAGE, REFUSALS]
    before = [path.read_text() if path.exists() else None for path in files]
    if args.refresh_refusals:
        manifests = [manifest for path in args.refresh_refusals for manifest in read_manifest(path.read_text())]
        REFUSALS.write_text(encode_refusals(refusals_from_manifests(manifests)) + '\n')
    scripts = fetch_scripts(args.vmangos_cache)
    registry = script_registry(scripts)
    cpp_references = entry_references(scripts)
    gaps = read_gaps()
    connection = connect(args.sqlite)
    world = World(connection, Refusals.load(), classic_profile(args.acid))
    refresh_causes(gaps, world.refusals.rules)
    rows = triage(world, registry, cpp_references, gaps)
    write_ledger(rows)
    by_bucket, by_kind, by_mechanism, creatures = write_triage(rows)
    print(f'{len(rows)} creatures; ' + '; '.join(f'bucket {b}: {by_bucket[b]} kinds, {len(creatures[b])} creatures' for b in BUCKETS))
    if args.check and before != [path.read_text() for path in files]:
        for path, text in zip(files, before):
            if text is None:
                path.unlink()
            else:
                path.write_text(text)
        raise SystemExit('the triage files are out of date')


if __name__ == '__main__':
    main()
