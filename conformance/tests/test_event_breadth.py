import importlib.util
from pathlib import Path
import sqlite3
import unittest
from unittest.mock import Mock, patch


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
    def test_elwynn_faire_opens_for_a_week_from_first_monday_in_even_months(self):
        for date, active in [('2026-12-06', False), ('2026-12-07', True),
                             ('2026-12-13', True), ('2026-12-14', False),
                             ('2027-01-04', False), ('2027-02-01', True)]:
            with self.subTest(date=date):
                midnight = events.datetime.fromisoformat(date).replace(tzinfo=events.timezone.utc)
                self.assertEqual(events._elwynn_open(midnight.timestamp()), active)

    def test_envoy_rotation_must_agree_across_possible_server_offsets(self):
        db = Mock()
        db.execute.return_value.fetchall.side_effect = lambda: [
            (next(starts), '2037-12-31 23:59:59', 30240, 6240)
        ]
        # Start after all three schedules have begun. May 22 starts the next 21-day cycle.
        for offset, expected in [(0, False), (1, True), (4, False), (8, False), (15, False), (22, True)]:
            starts = iter(['2020-05-01 00:00:01', '2020-05-08 00:00:01', '2020-05-15 00:00:01'])
            date = events.datetime(2020, 5, 22, 12, tzinfo=events.timezone.utc) + events.timedelta(days=offset)
            noon = date.timestamp()
            with self.subTest(date=date):
                self.assertEqual(events._envoy_window(db, noon, noon + 1), expected)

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

    def test_start_spell_requires_a_clean_stopped_control_at_the_same_spawn(self):
        db = sqlite3.connect(':memory:')
        self.addCleanup(db.close)
        db.executescript('''
            CREATE TABLE creature (guid, id, patch_min, patch_max, spawn_flags);
            CREATE TABLE game_event_creature_data (guid, event, entry_id, spell_start, patch);
            CREATE TABLE spell_template (entry, effect2, build);
            INSERT INTO creature VALUES (140, 5595, 0, 10, 0);
            INSERT INTO game_event_creature_data VALUES (140, 8, 5595, 26870, 10);
            INSERT INTO spell_template VALUES (26870, 77, 5875);
        ''')

        def sample(state, aura, low=140):
            name = 'game_event_amorous_8_' + state
            guid = (0xF130 << 48) | (5595 << 24) | low
            values = {'field_3': field(5595), 'field_47': field(aura)}
            unit = {'kind': field(2), 'guid': field(guid), 'values': field(values)}
            result = trace(name, {'checkpoint': 'opening', 'opcode': 169,
                                  'fields': {'objects': field([field(unit)])}})
            result['header'].update(behavior='game_events', scenario_sha256=events.EVENT_PAIRS[name])
            result['packets'].append({'checkpoint': 'check_spawn', 'opcode': 387,
                                      'stream': {'kind': 'reply'}, 'fields': {'guid': field(guid)}})
            return result

        active = sample('start', 26869)
        for control in (sample('stop', 26869), sample('stop', 0, low=141)):
            self.assertEqual(dict(events.event_observations(db, [control, active])), {})
        self.assertEqual(dict(events.event_observations(db, [sample('stop', 0), active])),
                         {13: ('game_event_amorous_8_start', 8)})
