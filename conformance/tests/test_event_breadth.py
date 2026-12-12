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
