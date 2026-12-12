"""Profession training and unlearning breadth from build-5875 skill abilities."""

from collections import defaultdict

from item_breadth import CREATE_KINDS, UPDATE_OBJECT_OPCODES, VALUES_KIND, value
from item_use_breadth import golden_traces
from spell_counts import BUILD, latest


KEY = 'profession_skill_lines'
TITLE = 'Profession skill lines'
UNIT = 'spell'
METHOD = (
    'Each profession is weighted by its distinct build-5875 SkillLineAbility spells with templates '
    'through build 5875. Coverage requires an owner skill line or rank-cap change and a '
    'matching learned or removed spell in the same Golden checkpoint. '
    'Handled means the Module has a trainer skill grant path for the line.'
)
# vmangos SharedDefines.h and SpellMgr.h. Poison and lockpicking are class skills.
NAMES = {
    129: 'First Aid', 164: 'Blacksmithing', 165: 'Leatherworking', 171: 'Alchemy',
    182: 'Herbalism', 185: 'Cooking', 186: 'Mining', 197: 'Tailoring', 202: 'Engineering',
    333: 'Enchanting', 356: 'Fishing', 393: 'Skinning',
}
SKILL_FIELDS = tuple((f'field_{i}', f'field_{i + 1}') for i in range(718, 718 + 128 * 3, 3))
LEARNED_SPELL = 0x12B
REMOVED_SPELL = 0x203


def profession_caps(words):
    return {line: value(words, ranks) >> 16
            for field, ranks in SKILL_FIELDS
            if (line := value(words, field) & 0xffff) in NAMES}


def transitions(trace):
    header = trace['header']
    states = {}
    changes = defaultdict(set)
    for packet in trace['packets']:
        recipient = packet.get('character')
        owner = header.get('characters', {}).get(recipient, header.get('character_guid', 0))
        if not owner or packet['opcode'] not in UPDATE_OBJECT_OPCODES:
            continue
        for block in value(packet['fields'], 'objects', []):
            obj = block['value']
            if value(obj, 'guid') != owner:
                continue
            update = value(obj, 'kind', None)
            words = value(obj, 'values', {})
            if update in CREATE_KINDS:
                states[recipient] = words
            elif update == VALUES_KIND and recipient in states:
                before = profession_caps(states[recipient])
                states[recipient] = states[recipient] | words
                checkpoint = packet['checkpoint']
                if checkpoint == 'opening':
                    continue
                after = profession_caps(states[recipient])
                for line in before.keys() | after.keys():
                    old, new = before.get(line, 0), after.get(line, 0)
                    if old != new:
                        opcode = LEARNED_SPELL if new > old else REMOVED_SPELL
                        changes[recipient, checkpoint, opcode].add(line)
    return changes


def measure(connection, traces):
    active = {spell for spell, in latest(connection, 'spell_template', 'entry', ['entry'])}
    users = defaultdict(set)
    for line, spell in connection.execute(
        'SELECT skill_id, spell_id FROM skill_line_ability WHERE build = ?', (BUILD,)
    ):
        if line in NAMES and spell in active:
            users[line].add(spell)

    covered = {}
    for trace in golden_traces(traces):
        changes = transitions(trace)
        scenario = trace['header']['scenario']
        for packet in trace['packets']:
            key = (packet.get('character'), packet['checkpoint'], packet['opcode'])
            for line in changes.get(key, ()):
                spell = value(packet['fields'], 'spell')
                if spell in users.get(line, ()):
                    evidence = (scenario, spell)
                    covered[line] = min(covered.get(line, evidence), evidence)

    return dict(users), covered, set(users), {line: NAMES[line] for line in users}
