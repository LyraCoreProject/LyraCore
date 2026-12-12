import importlib.util
from pathlib import Path
import sqlite3
import unittest
from unittest.mock import patch


spec = importlib.util.spec_from_file_location(
    'event_breadth', Path(__file__).parents[1] / 'event_breadth.py')
events = importlib.util.module_from_spec(spec)
spec.loader.exec_module(events)


def field(value):
    return {'value': value}


def menu(giver, icon):
    return {
        'opcode': 0x017D,
        'fields': {
            'guid': field((0xF130 << 48) | (giver << 24) | 100),
            'quests': field([field({'entry': field(42), 'icon': field(icon)})]),
        },
    }


def trace(scenario, packet, kind='golden'):
    return {'header': {'origin': {'kind': kind}, 'scenario': scenario}, 'packets': [packet]}


class EventBreadthTests(unittest.TestCase):
    def test_offer_needs_a_golden_available_quest_from_an_authored_giver(self):
        with sqlite3.connect(':memory:') as db:
            db.executescript('''
                CREATE TABLE creature_questrelation (id, quest, patch_min, patch_max);
                CREATE TABLE gameobject_questrelation (id, quest, patch_min, patch_max);
                INSERT INTO creature_questrelation VALUES (10, 42, 0, 10), (11, 42, 0, 9);
            ''')
            traces = [
                trace('available', menu(10, 5)),
                trace('a_turn_in', menu(10, 3)),
                trace('a_wrong_giver', menu(11, 5)),
                trace('a_replay', menu(10, 5), kind='candidate'),
                trace('a_passive_spawn', {'opcode': 0x00A9, 'fields': menu(10, 5)['fields']}),
            ]
            with patch.object(events, 'universe', return_value=({9: {7}}, {42: {7}})):
                _, covered, _, _ = events.measure(db, traces)
        self.assertEqual(covered, {9: ('available', 7)})

    def test_negative_spawn_needs_the_same_guid_and_a_completed_silence_barrier(self):
        db = sqlite3.connect(':memory:')
        self.addCleanup(db.close)
        db.executescript('''
            CREATE TABLE game_event_creature (guid, event);
            CREATE TABLE creature (guid, id, patch_min, patch_max, spawn_flags);
            CREATE TABLE pool_creature (guid, patch_min, patch_max);
            CREATE TABLE pool_creature_template (id, patch_min, patch_max);
            INSERT INTO game_event_creature VALUES (86354, -27);
            INSERT INTO creature VALUES (86354, 801, 0, 10, 0);
        ''')
        guid = (0xF130 << 48) | (801 << 24) | 86354

        def observed(state, opcode, subject):
            name = 'game_event_status_27_' + state
            sample = trace(name, {'checkpoint': 'day_creature', 'opcode': opcode,
                                  'fields': {'guid': field(subject)}})
            sample['header'].update(behavior='game_events', character_guid=3,
                                    scenario_sha256=events.EVENT_PAIRS[name])
            return sample

        present = observed('stop', 387, guid)
        absent = observed('start', 81, 3)
        for pair in ([present], [absent], [present, observed('start', 81, 4)],
                     [observed('stop', 387, guid + 1), absent], [present, observed('start', 387, guid)]):
            self.assertEqual(dict(events.event_observations(db, pair)), {})
        self.assertEqual(dict(events.event_observations(db, [present, absent])),
                         {5: ('game_event_status_27_stop', 27)})
        db.execute('INSERT INTO pool_creature VALUES (86354, 0, 10)')
        self.assertEqual(dict(events.event_observations(db, [present, absent])), {})
