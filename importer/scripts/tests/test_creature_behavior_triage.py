import importlib.util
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
        self.world.entry_of_guid = {500: 7}

    def test_a_command_runs_as_its_source(self):
        self.assertEqual(self.world.actors(command(), {3}), {3})

    def test_a_buddy_runs_the_command_only_after_the_final_swap(self):
        by_entry = command(target_type=triage.BUDDY_BY_ENTRY, target_param1=9)
        self.assertEqual(self.world.actors(by_entry, {3}), {3})
        self.assertEqual(self.world.actors({**by_entry, 'data_flags': triage.SWAP_FINAL}, {3}), {9})

    def test_a_guid_buddy_is_its_spawns_entry(self):
        by_guid = command(target_type=triage.BUDDY_BY_GUID, target_param1=500, data_flags=triage.SWAP_FINAL)
        self.assertEqual(self.world.actors(by_guid, set()), {7})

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


if __name__ == '__main__':
    unittest.main()
