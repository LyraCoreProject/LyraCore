from hashlib import sha256
import importlib.util
from pathlib import Path
import sqlite3
import unittest


spec = importlib.util.spec_from_file_location(
    'gossip_breadth', Path(__file__).parents[1] / 'gossip_breadth.py')
gossip = importlib.util.module_from_spec(spec)
spec.loader.exec_module(gossip)


def field(kind, value):
    return {'type': kind, 'value': value}


def menu(entry, greeting, *labels, high_guid=0xF130):
    options = [field('object', {
        'index': field('unsigned', index),
        'text': field('text_sha256', sha256(label.encode()).hexdigest()),
        'icon': field('unsigned', icon),
        'coded': field('unsigned', coded),
    }) for index, (label, icon, coded) in enumerate(labels)]
    return {'opcode': 0x017D, 'fields': {
        'guid': field('guid', (high_guid << 48) | (entry << 24) | 21),
        'text_id': field('unsigned', greeting),
        'options': field('list', options),
    }}


def trace(scenario, *packets, origin='golden'):
    return {'header': {'scenario': scenario, 'origin': {'kind': origin}}, 'packets': packets}


class GossipBreadthTests(unittest.TestCase):
    def setUp(self):
        self.connection = sqlite3.connect(':memory:')
        self.addCleanup(self.connection.close)
        self.connection.executescript('''
            CREATE TABLE creature_template(entry, patch, gossip_menu_id, npc_flags);
            CREATE TABLE gossip_menu(entry, text_id);
            CREATE TABLE broadcast_text(entry, male_text, female_text);
            CREATE TABLE gossip_menu_option(
                menu_id, id, option_id, option_icon, option_text, option_broadcast_text,
                npc_option_npcflag, action_menu_id, box_coded, PRIMARY KEY (menu_id, id));
        ''')

    def option(self, menu_id, source_id, kind, label, *, icon=0, broadcast=0, mask=1,
               target=0, coded=0):
        self.connection.execute('INSERT INTO gossip_menu_option VALUES (?,?,?,?,?,?,?,?,?)',
                                (menu_id, source_id, kind, icon, label, broadcast, mask,
                                 target, coded))

    def test_source_rows_have_stable_ids_and_handling_requires_a_world_option_path(self):
        self.option(0, 3, 5, 'Training')
        self.option(8, 3, 5, 'Training')
        self.option(0, 4, 2, 'Quest placeholder')
        self.option(0, 5, 12, 'Battleground')
        self.option(10, 0, 255, 'Unknown action')

        users, covered, handled, names = gossip.measure(self.connection, [])

        self.assertEqual(users, {2: {4}, 5: {3, (8 << 32) | 3}, 12: {5}, 255: {10 << 32}})
        self.assertEqual(covered, {})
        self.assertEqual(handled, {2, 5, 12})
        self.assertEqual(names[5], 'Trainer')

    def test_golden_options_match_patch_selected_creature_menu_and_reachable_submenu(self):
        self.connection.executescript('''
            INSERT INTO creature_template VALUES (20, 8, 9, 1), (20, 10, 10, 17), (20, 11, 11, 1);
            INSERT INTO gossip_menu VALUES (9, 100), (10, 100), (11, 100), (40, 400), (90, 400);
            INSERT INTO broadcast_text VALUES (7, 'Training', 'Train me');
        ''')
        self.option(9, 0, 3, 'Train me', icon=3)
        self.option(11, 0, 3, 'Train me', icon=3)
        self.option(10, 18, 5, 'Fallback label', icon=3, broadcast=7, mask=16)
        self.option(10, 20, 1, 'More', target=40)
        self.option(40, 4, 16, 'Yes', icon=11)
        self.option(90, 0, 3, 'Yes', icon=11)
        packets = [menu(20, 100, ('Train me', 3, 0), ('More', 0, 0)),
                   menu(20, 400, ('Yes', 11, 0))]

        users, covered, _, _ = gossip.measure(self.connection, [trace('z', *packets),
                                                                 trace('a', *packets)])

        self.assertEqual(covered, {1: ('a', (10 << 32) | 20), 5: ('a', (10 << 32) | 18),
                                   16: ('a', (40 << 32) | 4)})
        self.assertTrue(all(content in users[kind] for kind, (_, content) in covered.items()))

    def test_ambiguous_or_unmatched_packets_give_no_evidence(self):
        self.connection.executescript('''
            INSERT INTO creature_template VALUES (20, 10, 10, 1);
            INSERT INTO gossip_menu VALUES (10, 100), (40, 100);
        ''')
        self.option(10, 2, 1, 'More', target=40)
        self.option(10, 5, 5, 'Shared', icon=3)
        self.option(40, 5, 3, 'Shared', icon=3)
        self.option(10, 6, 5, 'Proof', icon=3, coded=1)
        self.option(10, 7, 3, 'Wrong flags', icon=1, mask=4)
        self.option(10, 8, 2, 'Quest placeholder')
        candidate = trace('a', menu(20, 100, ('Proof', 3, 1)), origin='candidate')
        golden = trace('b', menu(20, 100, ('Shared', 3, 0), ('Proof', 3, 0),
                                 ('Wrong flags', 1, 0), ('Quest placeholder', 0, 0)),
                       menu(20, 0xFFFFFF, ('More', 0, 0)), menu(21, 100, ('More', 0, 0)),
                       menu(20, 100, ('More', 0, 0), high_guid=0xF110),
                       {'opcode': 0x019F, 'fields': {'guid': field('guid', 20)}})

        self.assertEqual(gossip.measure(self.connection, [candidate, golden])[1], {})

    def test_menu_zero_is_a_fallback_only_when_the_creature_root_has_no_rows(self):
        self.connection.executescript('''
            INSERT INTO creature_template VALUES (20, 10, 10, 1), (21, 10, 11, 1);
            INSERT INTO gossip_menu VALUES (10, 100), (11, 100);
        ''')
        self.option(0, 1, 3, 'Default vendor', icon=1)
        self.option(11, 2, 1, 'Unavailable', mask=4)

        result = gossip.measure(self.connection, [
            trace('a', menu(21, 100, ('Default vendor', 1, 0))),
            trace('b', menu(20, 100, ('Default vendor', 1, 0))),
        ])

        self.assertEqual(result[1], {3: ('b', 1)})
