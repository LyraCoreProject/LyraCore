import importlib.util
from pathlib import Path
import sqlite3
import unittest


spec = importlib.util.spec_from_file_location(
    'gameobject_breadth', Path(__file__).parents[1] / 'gameobject_breadth.py')
gameobjects = importlib.util.module_from_spec(spec)
spec.loader.exec_module(gameobjects)


def field(kind, value):
    return {'type': kind, 'value': value}


def guid(entry, high=0xF110):
    return field('guid', (high << 48) | (entry << 24) | 42)


def update(entry, kind=0, index=14, high=0xF110, opcode=0x0A9):
    obj = {'kind': field('unsigned', kind), 'guid': guid(entry, high),
           'values': field('object', {f'field_{index}': field('unsigned', 0)})}
    return {'opcode': opcode, 'fields': {'objects': field('list', [field('object', obj)])}}


def trace(scenario, *packets, origin='golden'):
    return {'header': {'scenario': scenario, 'origin': {'kind': origin}}, 'packets': packets}


class GameObjectBreadthTests(unittest.TestCase):
    def setUp(self):
        self.connection = sqlite3.connect(':memory:')
        self.addCleanup(self.connection.close)
        self.connection.executescript('''
            CREATE TABLE gameobject_template(entry, patch, type);
            INSERT INTO gameobject_template VALUES
                (175611, 0, 7), (175611, 10, 0), (175611, 11, 6), (175612, 1, 0),
                (17156, 0, 1), (1731, 0, 3), (21680, 0, 16), (180184, 0, 25), (99, 11, 5);
        ''')

    def test_latest_patch_and_source_types_include_unhandled_fishing_holes(self):
        users, covered, handled, names = gameobjects.measure(self.connection, [])
        self.assertEqual(users, {0: {175611, 175612}, 1: {17156}, 3: {1731},
                                 16: {21680}, 25: {180184}})
        self.assertEqual(covered, {})
        self.assertEqual(handled, {0, 1, 3, 16})
        self.assertEqual(names[25], 'FISHINGHOLE')

    def test_state_values_choose_first_scenario_then_entry_including_zero_state(self):
        traces = [trace('z', update(175611)),
                  trace('a', update(175612), update(175611), update(17156, opcode=0x1F6))]
        self.assertEqual(gameobjects.measure(self.connection, traces)[1],
                         {0: ('a', 175611), 1: ('a', 17156)})

    def test_passive_visibility_queries_and_unrelated_updates_do_not_count(self):
        query = {'opcode': 0x05F, 'fields': {'entry': field('unsigned', 1731),
                                             'type': field('unsigned', 3)}}
        traces = [trace('gameobject_interaction', update(175611, kind=2), update(17156, kind=3),
                        update(1731, index=9), update(1731, high=0xF130), update(99), query),
                  trace('candidate', update(175611), origin='candidate')]
        self.assertEqual(gameobjects.measure(self.connection, traces)[1], {})

    def test_duel_flag_and_successful_gameobject_loot_are_direct_evidence(self):
        def loot(source, loot_type):
            return {'opcode': 0x160, 'fields': {'guid': source, 'loot_type': field('unsigned', loot_type)}}

        traces = [trace('a', loot(guid(1731), 0), loot(guid(1731, 0xF130), 1),
                        {'opcode': 0x167, 'fields': {'flag': guid(175611)}}),
                  trace('b', loot(guid(1731), 1), {'opcode': 0x167, 'fields': {'flag': guid(21680)}})]
        self.assertEqual(gameobjects.measure(self.connection, traces)[1],
                         {3: ('b', 1731), 16: ('b', 21680)})


if __name__ == '__main__':
    unittest.main()
