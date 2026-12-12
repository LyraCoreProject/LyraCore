import importlib.util
import json
from pathlib import Path
import unittest

spec = importlib.util.spec_from_file_location('triage', Path(__file__).parents[1] / 'creature-behavior-triage.py')
triage = importlib.util.module_from_spec(spec)
spec.loader.exec_module(triage)


def command(**fields):
    return {'target_type': 0, 'target_param1': 0, 'data_flags': 0, **fields}


class Actors(unittest.TestCase):
    def setUp(self):
        self.world = triage.World.__new__(triage.World)
        self.world.entries_of_guid = {500: {7, 8}}
        self.world.summon_spells = {8853}

    def test_a_command_runs_as_its_source(self):
        self.assertEqual(self.world.actors(command(), {3}), {3})

    def test_a_buddy_runs_the_command_only_after_the_final_swap(self):
        by_entry = command(target_type=triage.BUDDY_BY_ENTRY, target_param1=9)
        self.assertEqual(self.world.actors(by_entry, {3}), {3})
        self.assertEqual(self.world.actors({**by_entry, 'data_flags': triage.SWAP_FINAL}, {3}), {9})

    def test_a_guid_buddy_is_every_entry_its_spawn_can_take(self):
        by_guid = command(target_type=triage.BUDDY_BY_GUID, target_param1=500, data_flags=triage.SWAP_FINAL)
        self.assertEqual(self.world.actors(by_guid, set()), {7, 8})

    def test_a_flee_also_speaks_and_a_summon_spell_also_summons(self):
        self.assertEqual(self.world.kinds(command(command=triage.FLEE, datalong=0)), {'flee or help': None, 'speech': 'flee or help'})
        self.assertEqual(self.world.kinds(command(command=triage.CAST_SPELL, datalong=8853)), {'casts': None, 'summons': 'casts'})
        self.assertEqual(self.world.kinds(command(command=triage.CAST_SPELL, datalong=133)), {'casts': None})

    def test_a_summon_starts_its_script_as_the_summoned_creature(self):
        summon = command(command=triage.TEMP_SUMMON, datalong=1234, dataint2=55)
        self.assertEqual(list(self.world.children(summon, {3})), [(55, {1234})])
        for_all = command(command=triage.START_SCRIPT_FOR_ALL, datalong=66, datalong3=77)
        self.assertEqual(list(self.world.children(for_all, {3})), [(66, {77})])

    def test_an_initial_swap_runs_the_command_as_the_unknown_target(self):
        self.assertEqual(self.world.actors(command(data_flags=triage.SWAP_INITIAL), {3}), set())


class Description(unittest.TestCase):
    def test_a_triaged_description_reads_back_as_the_original(self):
        original = 'Creature 38 Defias Thug: missing speech; Refused translation: `eventai.condition:3804`. Alliance starter profile.'
        triaged = 'Creature 38 Defias Thug: missing speech; Refused translation: `eventai.condition:3804`. Bucket 1: EventAI rule LyraCore refuses. Alliance starter profile.'
        expected = ('38', 'Defias Thug', 'speech', 'Refused translation: `eventai.condition:3804`', 'Alliance starter profile')
        self.assertEqual(triage.DESCRIPTION.match(original).groups(), expected)
        self.assertEqual(triage.DESCRIPTION.match(triaged).groups(), expected)

    def test_a_mechanism_with_a_dot_reads_back_too(self):
        triaged = 'Creature 89 Infernal: missing casts; No vmangos EventAI. Bucket 1: creatures.auras rest spell holds no Aura. Outside current starter and Deadmines checks.'
        self.assertEqual(triage.DESCRIPTION.match(triaged).groups(), ('89', 'Infernal', 'casts', 'No vmangos EventAI', 'Outside current starter and Deadmines checks'))


CREATURE_AI = {
    'family': 'creature-ai',
    'counts': {'source_rules': 5, 'emitted_rules': 2, 'excluded_rules': 1, 'dropped_rules': 2, 'relays': 9},
    'findings': [
        {'code': 'eventai.command:15:parameters', 'occurrences': 1, 'source_ids': ['event:301:creature:3']},
        {'code': 'eventai.condition:85', 'occurrences': 1, 'source_ids': ['event:401:creature:4']},
    ],
    'scripts': {
        'generic_scripts': {'key': 'id', 'unsupported': [
            {'id': 9467, 'reason': 'script:9467:command:3:coordinates-type'},
            {'id': 314, 'reason': 'no-translated-event-starts-script'},
        ]},
        'quest_end_scripts': {'key': 'id', 'unsupported': []},
    },
}
CREATURES = {
    'family': 'creatures',
    'findings': [
        {'code': 'creatures.auras', 'occurrences': 2, 'source_ids': ['creature_template:89', 'creature_addon:1676']},
        {'code': 'creatures.addon-display', 'occurrences': 1, 'source_ids': ['18582']},
        {'code': 'creatures.formation', 'occurrences': 1, 'source_ids': ['113080']},
    ],
}
DIGEST = {
    'eventai_rule_counts': {'source_rules': 5, 'emitted_rules': 2, 'excluded_rules': 1, 'dropped_rules': 2},
    'eventai_refused_rules': {'301': [3, 'eventai.command:15:parameters'], '401': [4, 'eventai.condition:85']},
    'refused_scripts': {
        'generic_scripts': {'9467': 'command:3:coordinates-type', '314': 'no-translated-event-starts-script'},
        'quest_end_scripts': {},
    },
    'creatures_findings': {
        'creatures.auras': ['creature_template:89', 'creature_addon:1676'],
        'creatures.addon-display': ['18582'],
        'creatures.addon-equipment': [],
    },
}


class Manifest(unittest.TestCase):
    def test_the_importer_stderr_reads_as_its_manifest(self):
        stderr = 'filter: whole map 30\nWorld Source Compatibility Manifest\n' + json.dumps([CREATURE_AI], indent=2) + '\ncreature-ai: WARNING\n'
        self.assertEqual(triage.read_manifest(stderr), [CREATURE_AI])
        self.assertEqual(triage.read_manifest(json.dumps([CREATURES])), [CREATURES])

    def test_the_digest_keeps_refused_rules_scripts_and_creature_findings(self):
        self.assertEqual(triage.refusals_from_manifests([CREATURES, CREATURE_AI, {'family': 'quests'}]), DIGEST)

    def test_both_families_are_required(self):
        with self.assertRaises(SystemExit):
            triage.refusals_from_manifests([CREATURE_AI])

    def test_the_encoded_digest_reads_back(self):
        self.assertEqual(json.loads(triage.encode_refusals(DIGEST)), DIGEST)
        self.assertIn('\n  "301": [3, "eventai.command:15:parameters"],\n', triage.encode_refusals(DIGEST))

    def test_the_rule_counts_must_match_the_world_source(self):
        refusals = triage.Refusals(DIGEST)
        refusals.check(5, {201, 202, 301, 401})
        for source_rules, run_rules in [(6, {201, 202, 301, 401}), (5, {201, 202, 301, 402}), (5, {201, 301, 401})]:
            with self.assertRaises(SystemExit):
                refusals.check(source_rules, run_rules)


class EventAiRules(unittest.TestCase):
    def setUp(self):
        self.world = triage.World.__new__(triage.World)
        self.world.refusals = triage.Refusals(DIGEST)
        self.world.run_rules = {201, 202, 301, 401}
        self.world.flee_text_only, self.world.ranged_only = set(), set()
        self.world.events = {}
        self.world.templates = {3: {'spell_list_id': 0, 'auras': '', 'spawn_spell_id': 0, 'mount_display_id': 0, 'static_flags1': 0, 'flags_extra': 0}}
        self.world.spell_lists, self.world.addons, self.world.linking, self.world.groups = {}, {}, {}, {}

    def bucket(self, *actions):
        self.world.actions = {(3, 'casts'): set(actions)}
        return triage.references_for(self.world, 3, 'casts')

    def test_a_kind_is_bucket_one_when_a_refused_rule_carries_it(self):
        compiled = ('creature_ai_scripts', 201, 'creature_ai_scripts', 201, 15, None)
        refused = ('creature_ai_scripts', 301, 'creature_ai_scripts', 301, 15, None)
        self.assertEqual(self.bucket(compiled, refused), (1, ['EventAI rule LyraCore refuses'], ['creature_ai_scripts 301 command 15, rule 301, refused eventai.command:15:parameters']))

    def test_a_kind_is_bucket_zero_when_every_rule_carrying_it_compiled(self):
        started = ('creature_ai_scripts', 202, 'generic_scripts', 9000, 15, None)
        self.assertEqual(self.bucket(started), (0, ['EventAI rule LyraCore compiles'], ['generic_scripts 9000 command 15, rule 202']))

    def test_a_compiled_rule_does_the_side_effect_of_its_command(self):
        summon_cast = ('creature_ai_scripts', 201, 'creature_ai_scripts', 201, 15, 'casts')
        self.world.actions = {(3, 'summons'): {summon_cast}}
        self.assertEqual(triage.references_for(self.world, 3, 'summons')[:2], (0, ['EventAI casts command']))

    def test_a_rule_neither_server_runs_counts_for_no_bucket(self):
        self.assertEqual(self.bucket(('creature_ai_scripts', 999, 'creature_ai_scripts', 999, 15, None)), (3, [], []))

    def test_a_refused_script_is_bucket_one_whatever_starts_it(self):
        refused = ('quest_end_scripts', None, 'generic_scripts', 9467, 15, None)
        self.assertEqual(self.bucket(refused)[:2], (1, ['generic_scripts the importer refuses']))

    def test_retained_group_movement_and_evade_do_not_imply_group_assistance(self):
        self.world.actions = {}
        for flags in (1, 4, 15):
            self.world.groups = {3: [(5, flags, True)]}
            self.assertEqual(triage.references_for(self.world, 3, 'movement or combat controls')[0], 0)
            self.assertEqual(triage.references_for(self.world, 3, 'flee or help')[0], 0 if flags & 2 else 3)
        self.world.groups = {3: [(5, 2, True)]}
        self.world.linking = {3: [('creature_linking', 7, 1031)]}
        self.assertEqual(triage.references_for(self.world, 3, 'flee or help')[:2], (1, ['creature_linking']))
        self.world.groups = {3: [(5, 4, False)]}
        self.assertEqual(triage.references_for(self.world, 3, 'movement or combat controls')[0], 1)

    def test_a_health_rule_follows_the_manifest(self):
        self.world.actions = {}
        self.world.events = {3: [{'id': 201, 'event_type': 2, 'event_inverse_phase_mask': 0}]}
        self.assertEqual(triage.references_for(self.world, 3, 'phase or HP rules')[0], 0)
        self.world.events[3].append({'id': 401, 'event_type': 1, 'event_inverse_phase_mask': 1})
        self.assertEqual(triage.references_for(self.world, 3, 'phase or HP rules')[0], 1)

    def test_a_rest_aura_the_manifest_flags_holds_nothing(self):
        self.world.templates[89] = {**self.world.templates[3], 'auras': '19483'}
        self.world.actions = {}
        self.assertEqual(triage.references_for(self.world, 89, 'casts')[:2], (1, ['creatures.auras rest spell holds no Aura']))
        self.assertEqual(triage.references_for(self.world, 3, 'casts'), (3, [], []))


if __name__ == '__main__':
    unittest.main()
