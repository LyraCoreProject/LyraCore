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
            CREATE TABLE spell_template(entry, build, requiresSpellFocus);
            CREATE TABLE gameobject_template(entry, patch, type, data0, data1);
            INSERT INTO gameobject_template(entry, patch, type) VALUES
                (175611, 0, 7), (175611, 10, 0), (175611, 11, 6), (175612, 1, 0),
                (17156, 0, 1), (1731, 0, 3), (21680, 0, 16), (180184, 0, 25), (99, 11, 5);
        ''')

    def test_latest_patch_and_source_types_include_handled_fishing_holes(self):
        users, covered, handled, names = gameobjects.measure(self.connection, [])
        self.assertEqual(users, {0: {175611, 175612}, 1: {17156}, 3: {1731},
                                 16: {21680}, 25: {180184}})
        self.assertEqual(covered, {})
        self.assertEqual(handled, {0, 1, 3, 16, 25})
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

    def test_only_spell_hits_and_real_quest_offers_name_interacted_objects(self):
        self.connection.execute('INSERT INTO gameobject_template(entry, patch, type) VALUES (31, 10, 2)')
        casts = {'opcode': 0x132, 'fields': {
            'hits': field('list', [guid(175611), guid(17156, 0xF130)]),
            'misses': field('list', [guid(17156)])}}

        def details(entry, quest):
            return {'opcode': 0x188, 'fields': {'guid': guid(entry), 'entry': field('unsigned', quest)}}

        despawn = {'opcode': 533, 'fields': {'guid': guid(175611)}}
        destroy = {'opcode': 170, 'fields': {'guid': guid(175611)}}
        self.assertEqual(gameobjects.measure(self.connection, [
            trace('no_despawn', casts, destroy),
            trace('later', casts, despawn, dict(destroy, checkpoint='next'))])[1], {})
        traces = [trace('a', casts, despawn, destroy, details(31, 0), details(17156, 1)),
                  trace('b', details(31, 1))]
        self.assertEqual(gameobjects.measure(self.connection, traces)[1],
                         {0: ('a', 175611), 2: ('b', 31)})

    def test_spatial_evidence_needs_a_unique_in_range_focus_or_a_matching_seat(self):
        def point(x):
            return field('object', {k: field('float', v) for k, v in zip('xyz', (x, 0, 0))})

        def create(subject, x):
            return field('object', {'kind': field('unsigned', 2), 'guid': subject,
                                    'movement': field('object', {'position': point(x)})})

        def record(*objects, cast=29116, state=5, destination=3):
            owner = field('guid', 1)
            t = trace('test', {
                'opcode': 169, 'checkpoint': 'opening',
                'fields': {'objects': field('list', [create(owner, 0), *objects])}},
                {'opcode': 306, 'checkpoint': 'use',
                 'fields': {'caster': owner, 'spell': field('unsigned', cast)}},
                {'opcode': 199, 'checkpoint': 'use',
                 'fields': {'guid': owner, 'position': point(destination)}},
                {'opcode': 669, 'checkpoint': 'use', 'fields': {'state': field('unsigned', state)}})
            t['header']['character_guid'] = 1
            return list(gameobjects.spatial_evidence(
                t, {1943: (8, 4, 5), 1944: (8, 4, 5), 2413: (7, 1, 1)}, {29116: 4}))

        focus, seat = create(guid(1943), 2), create(guid(2413), 3)
        self.assertEqual(record(focus, seat), [guid(1943)['value'], guid(2413)['value']])
        self.assertEqual(record(focus, seat, cast=1, state=4), [])
        self.assertEqual(record(focus, create(guid(1944), 3)), [])
        self.assertEqual(record(create(guid(1943), 6), seat, destination=1), [])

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
